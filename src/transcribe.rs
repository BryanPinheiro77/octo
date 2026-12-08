use serde::{Deserialize, Serialize};

/// The speech-to-text engine that turns the microphone into text. Both run
/// locally on the user's machine; the model files are downloaded on demand.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    /// Faster Whisper (CTranslate2). The default; uses the GPU on NVIDIA cards.
    #[default]
    FasterWhisper,
    /// whisper.cpp (via pywhispercpp). Runs on the processor on any machine.
    WhisperCpp,
}

impl Engine {
    pub const ALL: [Engine; 2] = [Engine::FasterWhisper, Engine::WhisperCpp];

    pub fn label(self) -> &'static str {
        match self {
            Engine::FasterWhisper => "faster-whisper",
            Engine::WhisperCpp => "whisper-cpp",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|engine| engine.label() == text)
    }
}

/// Where the model runs. `Auto` uses the GPU when the engine and the machine
/// support it, otherwise the processor.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Compute {
    #[default]
    Auto,
    Gpu,
    Cpu,
}

impl Compute {
    pub const ALL: [Compute; 3] = [Compute::Auto, Compute::Gpu, Compute::Cpu];

    pub fn label(self) -> &'static str {
        match self {
            Compute::Auto => "auto",
            Compute::Gpu => "gpu",
            Compute::Cpu => "cpu",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|compute| compute.label() == text)
    }
}

/// The Whisper model sizes offered, smallest and fastest first. Every one is
/// multilingual. Larger models are more accurate and slower.
pub const MODELS: [&str; 6] = ["tiny", "base", "small", "medium", "large-v3", "large-v3-turbo"];

/// The model picked when none was chosen: a good balance of speed and accuracy.
pub const DEFAULT_MODEL: &str = "base";

/// The dictation shortcut set when none was chosen, written the way the
/// sidecar's hotkey listener (pynput) spells it. The user can set any key or
/// combination; the window captures it and stores it in the same spelling.
pub const DEFAULT_SHORTCUT: &str = "<ctrl>+<shift>+<space>";

/// True when `model` is one Octo offers. Guards values read from the config.
pub fn is_known_model(model: &str) -> bool {
    MODELS.contains(&model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_and_compute_survives_a_label_round_trip() {
        for engine in Engine::ALL {
            assert_eq!(Engine::parse(engine.label()), Some(engine));
        }
        for compute in Compute::ALL {
            assert_eq!(Compute::parse(compute.label()), Some(compute));
        }
        assert_eq!(Engine::default(), Engine::FasterWhisper, "Faster Whisper is the default engine");
        assert_eq!(Compute::default(), Compute::Auto);
    }

    #[test]
    fn a_label_is_matched_without_case_or_surrounding_space_and_an_unknown_one_is_none() {
        assert_eq!(Engine::parse("  Faster-Whisper "), Some(Engine::FasterWhisper));
        assert_eq!(Engine::parse("WHISPER-CPP"), Some(Engine::WhisperCpp));
        assert_eq!(Engine::parse("vosk"), None);
        assert_eq!(Compute::parse("GPU"), Some(Compute::Gpu));
        assert_eq!(Compute::parse("tpu"), None);
    }

    #[test]
    fn the_default_model_is_one_that_is_offered() {
        assert!(is_known_model(DEFAULT_MODEL));
        assert!(is_known_model("large-v3-turbo"));
        assert!(!is_known_model("enormous"));
    }

    #[test]
    fn the_default_shortcut_is_spelled_the_way_the_hotkey_listener_expects() {
        assert!(DEFAULT_SHORTCUT.contains("<ctrl>"));
        assert!(DEFAULT_SHORTCUT.split('+').count() >= 2, "a chord, so it does not fire by accident");
        assert!(
            DEFAULT_SHORTCUT
                .split('+')
                .all(|part| part.chars().count() == 1 || (part.starts_with('<') && part.ends_with('>'))),
            "pynput only parses a single character or a named key in angle brackets"
        );
    }
}
