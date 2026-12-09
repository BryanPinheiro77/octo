"""Octo transcription sidecar.

A separate process, spawned by Octo only while transcription is turned on, so
the speech-to-text model never lives in Octo's own memory. It loads a local
Whisper model once, listens for the dictation shortcut, records the
microphone, transcribes, and types the result wherever the cursor is.

It speaks newline-delimited JSON on stdout, one object per line, flushed at
once: {"status": "..."}, {"text": "..."}, {"error": "..."} and, while
listening, {"level": 0..1} about twenty times a second so the pill can draw the
microphone. It also reads commands, one word per line, on stdin: "start",
"stop", "toggle", "pause", "resume", "quit", so the Octo window can drive it
as well. "pause" makes the shortcut deaf while Octo records a new one.

The shortcut works two ways. Hold it to dictate only while it is held. Tap it
twice quickly to latch dictation on, then tap it once more to stop.

The key listener and the stdin loop never touch the engine directly: they only
drop a word into a queue that a single worker thread drains. On Windows the
key listener is a low-level keyboard hook, and anything slow run inside its
callback freezes the whole keyboard and makes Windows drop the hook, so the
callback must return at once.

Run with --list-mics to print the input devices as JSON and exit. Run with
--meter to only print {"level": ...} for --device, so Settings can show that a
microphone hears; it ends when stdin closes, so it never outlives Octo.

Nothing here reaches the network except the engines' one-time model download,
into the folder Octo passes through the environment.
"""

import argparse
import json
import math
import os
import queue
import sys
import threading
import time


SAMPLE_RATE = 16000
LEVEL_EVERY = 0.05
LEVEL_GAIN = 4.0
METER_MAX_SECONDS = 600
SILENCE_RMS = 0.002
MODIFIER_KEYS = frozenset(
    f"<{name}{side}>" for name in ("ctrl", "shift", "alt", "cmd") for side in ("", "_l", "_r")
) | {"<alt_gr>"}

_EMIT_LOCK = threading.Lock()


def emit(**message):
    line = json.dumps(message) + "\n"
    with _EMIT_LOCK:
        sys.stdout.write(line)
        sys.stdout.flush()


def log(*parts):
    print(*parts, file=sys.stderr, flush=True)


def list_mics():
    import sounddevice as sd

    mics = []
    for index, device in enumerate(sd.query_devices()):
        if device.get("max_input_channels", 0) > 0:
            mics.append({"index": index, "name": device["name"]})
    emit(mics=mics)


def device_index(name):
    if not name:
        return None
    import sounddevice as sd

    for index, device in enumerate(sd.query_devices()):
        if device.get("max_input_channels", 0) > 0 and device["name"] == name:
            return index
    return None


def languages_of(raw):
    """The chosen languages, in order. One means force it; zero or more than one
    means let the engine detect it, which is how dictation in two languages
    works."""
    return [part.strip() for part in (raw or "").replace(",", " ").split() if part.strip()]


def loudness(rms):
    """Map a raw RMS to 0..1 on a gentle curve, so quiet speech still moves the
    bars and shouting does not pin them."""
    return max(0.0, min(1.0, math.sqrt(rms * LEVEL_GAIN)))


def rms(indata):
    total = float((indata * indata).sum())
    return math.sqrt(total / indata.size) if indata.size else 0.0


def heard(audio):
    """False for no audio or a recording that is only silence, so the engine
    is never asked to transcribe nothing."""
    return audio is not None and len(audio) > 0 and rms(audio) >= SILENCE_RMS


def normalize_shortcut(spec):
    """Older Octo saved "<ctrl>+<shift>+space"; the hotkey parser only takes
    named keys inside angle brackets, so wrap any bare name of two letters or
    more: "space" becomes "<space>"."""
    parts = [part.strip() for part in (spec or "").split("+") if part.strip()]
    return "+".join(part if len(part) == 1 or part.startswith("<") else f"<{part.lower()}>" for part in parts)


def meter(mic):
    import sounddevice as sd

    level = [0.0]

    def callback(indata, _frames, _time, _status):
        level[0] = rms(indata)

    def until_stdin_closes():
        for _line in sys.stdin:
            pass
        os._exit(0)

    threading.Thread(target=until_stdin_closes, name="octo-transcribe-meter-stdin", daemon=True).start()
    try:
        stream = sd.InputStream(samplerate=SAMPLE_RATE, channels=1, dtype="float32", device=device_index(mic), callback=callback)
    except Exception as error:  # noqa: BLE001 - a missing microphone is reported, not raised
        emit(error=str(error))
        return 1
    with stream:
        end = time.monotonic() + METER_MAX_SECONDS
        while time.monotonic() < end:
            emit(level=round(loudness(level[0]), 3))
            time.sleep(LEVEL_EVERY)
    return 0


class Recorder:
    """Buffers microphone audio between start and stop as mono float32, and
    keeps the loudness of the latest block for the level meter."""

    def __init__(self, mic):
        import sounddevice as sd

        self._sd = sd
        self._mic = device_index(mic)
        self._stream = None
        self._chunks = []
        self._level = 0.0
        self._lock = threading.Lock()

    def _callback(self, indata, _frames, _time, _status):
        with self._lock:
            self._chunks.append(indata.copy())
        self._level = rms(indata)

    def level(self):
        return self._level

    def start(self):
        self.stop(discard=True)
        with self._lock:
            self._chunks = []
        self._level = 0.0
        self._stream = self._sd.InputStream(
            samplerate=SAMPLE_RATE,
            channels=1,
            dtype="float32",
            device=self._mic,
            callback=self._callback,
        )
        self._stream.start()

    def stop(self, discard=False):
        if self._stream is not None:
            self._stream.stop()
            self._stream.close()
            self._stream = None
        self._level = 0.0
        import numpy as np

        with self._lock:
            chunks = self._chunks
            self._chunks = []
        if discard:
            return None
        if not chunks:
            return np.zeros(0, dtype="float32")
        return np.concatenate(chunks, axis=0).reshape(-1)


def _faster_whisper_placement(compute):
    if compute == "cpu":
        return "cpu", "int8"
    return "cuda", "float16"


class FasterWhisper:
    """Loads on the graphics card when asked or when Automatic finds one, and
    proves it with a short warm-up: a card can load the model and still lack
    a CUDA library (cublas, cudnn) that only fails on the first transcription.
    Automatic then falls back to the processor instead of failing every time."""

    def __init__(self, model, compute):
        from faster_whisper import WhisperModel

        self._new = WhisperModel
        self._name = model
        self._compute = compute
        device, compute_type = _faster_whisper_placement(compute)
        try:
            self._model = WhisperModel(model, device=device, compute_type=compute_type)
            self._warm_up()
        except Exception as error:  # noqa: BLE001 - any card failure falls back in Automatic
            if device != "cuda" or compute == "gpu":
                raise
            log("graphics card unusable, using the processor:", repr(error))
            self._on_cpu()

    def _on_cpu(self):
        self._model = self._new(self._name, device="cpu", compute_type="int8")

    def _warm_up(self):
        import numpy as np

        segments, _info = self._model.transcribe(np.zeros(SAMPLE_RATE // 2, dtype="float32"), language="en", beam_size=1)
        for _segment in segments:
            pass

    def _run(self, audio, language):
        segments, _info = self._model.transcribe(audio, language=language, beam_size=5, vad_filter=True)
        return "".join(segment.text for segment in segments).strip()

    def transcribe(self, audio, languages):
        language = languages[0] if len(languages) == 1 else None
        try:
            return self._run(audio, language)
        except RuntimeError as error:
            if self._compute == "gpu":
                raise
            log("graphics card failed mid-run, using the processor:", repr(error))
            self._on_cpu()
            return self._run(audio, language)


class WhisperCpp:
    def __init__(self, model, _compute):
        from pywhispercpp.model import Model

        self._model = Model(model, print_realtime=False, print_progress=False)

    def transcribe(self, audio, languages):
        language = languages[0] if len(languages) == 1 else "auto"
        segments = self._model.transcribe(audio, language=language)
        return "".join(segment.text for segment in segments).strip()


def build_engine(name, model, compute):
    if name == "whisper-cpp":
        return WhisperCpp(model, compute)
    return FasterWhisper(model, compute)


class Session:
    """Holds the engine, recorder and typist. The worker thread is the only one
    that calls start and stop, so the engine is never touched from two threads
    at once; the shortcut and stdin only enqueue words."""

    def __init__(self, engine, recorder, languages):
        self._engine = engine
        self._recorder = recorder
        self._languages = languages
        self._typist = None
        self._listening = False

    def _typer(self):
        if self._typist is None:
            from pynput.keyboard import Controller

            self._typist = Controller()
        return self._typist

    def _meter(self):
        while self._listening:
            emit(level=round(loudness(self._recorder.level()), 3))
            time.sleep(LEVEL_EVERY)

    def start(self):
        if self._listening:
            return
        try:
            self._recorder.start()
            self._listening = True
            emit(status="listening")
            threading.Thread(target=self._meter, name="octo-transcribe-meter", daemon=True).start()
        except Exception as error:  # noqa: BLE001 - report to Octo, keep serving
            log("start failed:", repr(error))
            emit(error=str(error))

    def stop(self):
        if not self._listening:
            return
        self._listening = False
        emit(status="transcribing")
        try:
            audio = self._recorder.stop()
            text = self._engine.transcribe(audio, self._languages) if heard(audio) else ""
            if text:
                self._type(text)
            emit(text=text)
        except Exception as error:  # noqa: BLE001
            log("transcribe failed:", repr(error))
            emit(error=str(error))
        emit(status="ready")

    def cancel(self):
        if not self._listening:
            return
        self._listening = False
        try:
            self._recorder.stop()
        except Exception as error:  # noqa: BLE001
            log("cancel failed:", repr(error))
        emit(status="ready")

    def toggle(self):
        if self._listening:
            self.stop()
        else:
            self.start()

    def _type(self, text):
        try:
            self._typer().type(text)
        except Exception as error:  # noqa: BLE001 - typing can fail without permission
            log("type failed:", repr(error))
            emit(error=str(error))


class Gesture:
    """Turns presses and releases of the shortcut into "start" and "stop".

    A press starts dictation at once. Releasing after a hold stops it. A quick
    tap waits a moment: if a second press comes in that moment the two taps
    latch dictation on, and it keeps going until the next press; if not, the tap
    ends like a short hold. A delayed gesture, used for a shortcut that is a
    single modifier, starts only when the key has been held for ARM seconds
    with no other key: a tap never starts it, and another key pressed first
    means the modifier was part of a typed combination. Pure timing, no
    keyboard, so it can be tested."""

    TAP = 0.35
    DOUBLE = 0.45
    ARM = 0.15

    def __init__(self, send, clock=time.monotonic, timer=threading.Timer, delayed=False):
        self._send = send
        self._clock = clock
        self._timer = timer
        self._delayed = delayed
        self._pressed_at = 0.0
        self._latched = False
        self._ending = False
        self._started = False
        self._arming = None
        self._pending = None
        self._lock = threading.Lock()

    def _emit(self, word):
        self._started = word == "start"
        self._send(word)

    def press(self):
        with self._lock:
            if self._latched:
                self._latched = False
                self._ending = True
                self._emit("stop")
                return
            if self._pending is not None:
                self._pending.cancel()
                self._pending = None
                self._latched = True
                if not self._started:
                    self._emit("start")
                return
            self._pressed_at = self._clock()
            if self._delayed:
                self._arming = self._timer(self.ARM, self._arm)
                self._arming.daemon = True
                self._arming.start()
                return
            self._emit("start")

    def release(self):
        with self._lock:
            if self._ending:
                self._ending = False
                return
            if self._latched or self._pending is not None:
                return
            if self._arming is not None:
                self._arming.cancel()
                self._arming = None
            elif self._clock() - self._pressed_at >= self.TAP:
                self._emit("stop")
                return
            self._pending = self._timer(self.DOUBLE, self._lapse)
            self._pending.daemon = True
            self._pending.start()

    def cancel(self):
        with self._lock:
            if self._ending:
                return
            if self._arming is not None:
                self._arming.cancel()
                self._arming = None
                self._ending = True
                return
            if self._pending is not None:
                self._pending.cancel()
                self._pending = None
            self._latched = False
            self._ending = True
            self._emit("cancel")

    def _arm(self):
        with self._lock:
            if self._arming is None:
                return
            self._arming = None
            self._emit("start")

    def _lapse(self):
        with self._lock:
            if self._pending is None:
                return
            self._pending = None
            if not self._latched and self._started:
                self._emit("stop")


class Shortcut:
    """Watches one key chord with a raw listener, so it sees releases too, and
    feeds the Gesture. Its callbacks only touch a few sets and the queue."""

    def __init__(self, spec, gesture, paused):
        from pynput import keyboard

        self._keyboard = keyboard
        self._gesture = gesture
        self._paused = paused
        self._keys = set(keyboard.HotKey.parse(normalize_shortcut(spec)))
        self._down = set()
        self._held = False
        self._listener = None

    def start(self):
        self._listener = self._keyboard.Listener(on_press=self._on_press, on_release=self._on_release)
        self._listener.daemon = True
        self._listener.start()

    def _on_press(self, key):
        key = self._listener.canonical(key)
        if self._paused.is_set():
            return
        if key not in self._keys:
            if self._held and len(self._keys) == 1:
                self._gesture.cancel()
            return
        self._down.add(key)
        if not self._held and self._down >= self._keys:
            self._held = True
            self._gesture.press()

    def _on_release(self, key):
        key = self._listener.canonical(key)
        if key not in self._keys:
            return
        self._down.discard(key)
        if self._held:
            self._held = False
            self._gesture.release()


def is_single_modifier(spec):
    parts = normalize_shortcut(spec).split("+")
    return len(parts) == 1 and parts[0] in MODIFIER_KEYS


def listen_for_shortcut(spec, work, paused):
    if not spec:
        return
    try:
        Shortcut(spec, Gesture(work.put, delayed=is_single_modifier(spec)), paused).start()
    except Exception as error:  # noqa: BLE001 - a bad shortcut should not take the process down
        log("shortcut failed:", repr(error))
        emit(error=str(error))


def serve(args):
    languages = languages_of(args.language)
    emit(status="loading")
    try:
        engine = build_engine(args.engine, args.model, args.compute)
        recorder = Recorder(args.device)
    except Exception as error:  # noqa: BLE001 - report any load failure to Octo
        log("load failed:", repr(error))
        emit(error=str(error))
        return 1
    session = Session(engine, recorder, languages)

    work = queue.Queue()
    paused = threading.Event()
    listen_for_shortcut(args.shortcut, work, paused)

    def drain():
        while True:
            word = work.get()
            if word == "quit":
                return
            if word == "toggle":
                session.toggle()
            elif word == "start":
                session.start()
            elif word == "stop":
                session.stop()
            elif word == "cancel":
                session.cancel()

    threading.Thread(target=drain, name="octo-transcribe-worker", daemon=True).start()
    emit(status="ready")

    for line in sys.stdin:
        command = line.strip()
        if command == "quit":
            break
        if command == "pause":
            paused.set()
        elif command == "resume":
            paused.clear()
        elif command in ("toggle", "start", "stop"):
            work.put(command)
    work.put("quit")
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", default="faster-whisper")
    parser.add_argument("--model", default="base")
    parser.add_argument("--compute", default="auto")
    parser.add_argument("--language", default="")
    parser.add_argument("--device", default="")
    parser.add_argument("--shortcut", default="")
    parser.add_argument("--list-mics", action="store_true")
    parser.add_argument("--meter", action="store_true")
    args = parser.parse_args()
    if args.list_mics:
        list_mics()
        return 0
    if args.meter:
        return meter(args.device)
    return serve(args)


if __name__ == "__main__":
    sys.exit(main())
