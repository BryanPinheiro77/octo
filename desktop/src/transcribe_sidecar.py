"""Octo transcription sidecar.

A separate process, spawned by Octo only while transcription is turned on, so
the speech-to-text model never lives in Octo's own memory. It loads a local
Whisper model once, listens for the dictation shortcut, records the
microphone, transcribes, and types the result wherever the cursor is.

It speaks newline-delimited JSON on stdout, one object per line, flushed at
once: {"status": "..."}, {"text": "..."} and {"error": "..."}. It also reads
commands, one word per line, on stdin: "start", "stop", "quit", so the Octo
window can drive it as well as the shortcut.

Run with --list-mics to print the input devices as JSON and exit.

Nothing here reaches the network except the engines' one-time model download,
into the folder Octo passes through the environment.
"""

import argparse
import json
import sys
import threading


SAMPLE_RATE = 16000


def emit(**message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()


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


class Recorder:
    """Buffers microphone audio between start and stop as mono float32."""

    def __init__(self, mic):
        import sounddevice as sd

        self._sd = sd
        self._mic = device_index(mic)
        self._stream = None
        self._chunks = []
        self._lock = threading.Lock()

    def _callback(self, indata, _frames, _time, _status):
        with self._lock:
            self._chunks.append(indata.copy())

    def start(self):
        self.stop(discard=True)
        with self._lock:
            self._chunks = []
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
    def __init__(self, model, compute):
        from faster_whisper import WhisperModel

        device, compute_type = _faster_whisper_placement(compute)
        try:
            self._model = WhisperModel(model, device=device, compute_type=compute_type)
        except Exception:
            if device == "cuda" and compute != "gpu":
                self._model = WhisperModel(model, device="cpu", compute_type="int8")
            else:
                raise

    def transcribe(self, audio, language):
        segments, _info = self._model.transcribe(audio, language=language or None, beam_size=5)
        return "".join(segment.text for segment in segments).strip()


class WhisperCpp:
    def __init__(self, model, _compute):
        from pywhispercpp.model import Model

        self._model = Model(model, print_realtime=False, print_progress=False)

    def transcribe(self, audio, language):
        segments = self._model.transcribe(audio, language=language or "auto")
        return "".join(segment.text for segment in segments).strip()


def build_engine(name, model, compute):
    if name == "whisper-cpp":
        return WhisperCpp(model, compute)
    return FasterWhisper(model, compute)


class Session:
    """Holds the engine, recorder and typist and toggles between listening and
    transcribing. Every public method is safe to call from the stdin loop and
    from the shortcut listener thread."""

    def __init__(self, engine, recorder):
        self._engine = engine
        self._recorder = recorder
        self._typist = None
        self._listening = False
        self._lock = threading.Lock()

    def _typer(self):
        if self._typist is None:
            from pynput.keyboard import Controller

            self._typist = Controller()
        return self._typist

    def start(self):
        with self._lock:
            if self._listening:
                return
            try:
                self._recorder.start()
                self._listening = True
                emit(status="listening")
            except Exception as error:  # noqa: BLE001 - report to Octo, keep serving
                emit(error=str(error))

    def stop(self):
        with self._lock:
            if not self._listening:
                return
            self._listening = False
            emit(status="transcribing")
            try:
                audio = self._recorder.stop()
                text = self._engine.transcribe(audio, LANGUAGE) if audio is not None and len(audio) else ""
                if text:
                    self._type(text)
                emit(text=text)
            except Exception as error:  # noqa: BLE001
                emit(error=str(error))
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
            emit(error=str(error))


LANGUAGE = ""


def listen_for_shortcut(shortcut, session):
    if not shortcut:
        return
    try:
        from pynput import keyboard
    except Exception as error:  # noqa: BLE001
        emit(error=str(error))
        return
    listener = keyboard.GlobalHotKeys({shortcut: session.toggle})
    listener.daemon = True
    listener.start()


def serve(args):
    global LANGUAGE
    LANGUAGE = args.language
    emit(status="loading")
    try:
        engine = build_engine(args.engine, args.model, args.compute)
        recorder = Recorder(args.device)
    except Exception as error:  # noqa: BLE001 - report any load failure to Octo
        emit(error=str(error))
        return 1
    session = Session(engine, recorder)
    listen_for_shortcut(args.shortcut, session)
    emit(status="ready")
    for line in sys.stdin:
        command = line.strip()
        if command == "start":
            session.start()
        elif command == "stop":
            session.stop()
        elif command == "quit":
            break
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
    args = parser.parse_args()
    if args.list_mics:
        list_mics()
        return 0
    return serve(args)


if __name__ == "__main__":
    sys.exit(main())
