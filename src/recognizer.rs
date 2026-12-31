//! One spoken request in, text out.

use std::collections::HashMap;
use std::panic::resume_unwind;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use tinyasr::lid::{self, Mode};
use tinyasr::{ContextGraph, Models, Transcription, Word};

const DETECTOR_WEIGHT: f32 = 2.0;
const ASKED_LANGUAGE_BONUS: f32 = 2.0;

pub struct Recognizer {
    models: Vec<Models>,
    detector: Option<lid::Model>,
    spoken: Vec<String>,
    beam: usize,
    phrases: Vec<String>,
    hints: Mutex<Arc<Hints>>,
}

#[derive(Default)]
struct Hints {
    phrases: Vec<String>,
    graphs: HashMap<String, Option<ContextGraph>>,
}

#[derive(Debug)]
pub struct Heard {
    pub text: String,
    pub language: String,
    score: f32,
}

impl Recognizer {
    pub fn new(
        models: Vec<Models>,
        detector: Option<lid::Model>,
        spoken: &[String],
        beam: usize,
        phrases: Vec<String>,
    ) -> Result<Self, String> {
        let mut rec = Recognizer { models, detector, spoken: Vec::new(), beam, phrases, hints: Mutex::default() };
        let languages = rec.languages();
        let spoken = match spoken {
            [] => languages.first().map(|l| l.to_string()).into_iter().collect(),
            _ => spoken.iter().map(|l| supported(&languages, l).map(str::to_string)).collect::<Result<Vec<_>, _>>()?,
        };
        if spoken.is_empty() {
            return Err("the model names no language".into());
        }
        if spoken.len() > 1 && rec.detector.is_none() {
            return Err("several languages need --detector".into());
        }
        rec.spoken = spoken;
        rec.set_names(Vec::new())?;
        Ok(rec)
    }

    pub fn bundles(&self) -> impl Iterator<Item = Vec<&str>> {
        self.models.iter().map(Models::langs)
    }

    pub fn languages(&self) -> Vec<&str> {
        self.bundles().flatten().collect()
    }

    pub fn spoken(&self) -> &[String] {
        &self.spoken
    }

    pub fn set_names(&self, names: Vec<String>) -> Result<(), String> {
        let phrases = [self.phrases.clone(), names].concat();
        let graph = |l: &String| Ok((l.clone(), self.graph(l, phrases.iter())?));
        let graphs = self.spoken.iter().map(graph).collect::<Result<_, String>>()?;
        *self.hints.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(Hints { phrases, graphs });
        Ok(())
    }

    /// `extra`: phrases sent with this request.
    pub fn transcribe(&self, pcm: &[f32], asked: Option<&str>, extra: &[String]) -> Result<Heard, String> {
        let languages = candidates(&self.languages(), &self.spoken, asked)?;
        let hints = self.hints.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let hinted = |l: &str| match hints.graphs.get(l) {
            Some(graph) if extra.is_empty() => Ok(graph.clone()),
            _ => self.graph(l, hints.phrases.iter().chain(extra)),
        };
        let (heard, odds) = thread::scope(|s| {
            let decode = |l: &str| self.decode(pcm, l, self.beam, hinted(l)?);
            let decoders: Vec<_> = languages.iter().map(|l| s.spawn(move || decode(l))).collect();
            let odds = self.odds(pcm, &languages);
            let heard = decoders.into_iter().map(|d| d.join().unwrap_or_else(|e| resume_unwind(e)));
            (heard.collect::<Result<Vec<_>, _>>(), odds)
        });
        match best(heard?, &odds) {
            Ok(heard) => Ok(heard),
            // the beam search can come out empty on a very short command the greedy search does hear
            Err(likeliest) => self.decode(pcm, languages[likeliest], 1, None),
        }
    }

    fn model(&self, language: &str) -> Result<&Models, String> {
        let speaks = |m: &&Models| m.langs().contains(&language);
        self.models.iter().find(speaks).ok_or_else(|| format!("no model for {language}"))
    }

    fn graph<'a>(
        &self,
        language: &str,
        phrases: impl Iterator<Item = &'a String>,
    ) -> Result<Option<ContextGraph>, String> {
        let phrases: Vec<&str> = phrases.map(String::as_str).collect();
        self.model(language)?.context_graph(language, &phrases)
    }

    fn decode(&self, pcm: &[f32], language: &str, beam: usize, hints: Option<ContextGraph>) -> Result<Heard, String> {
        let mut t = Transcription::new(self.model(language)?, language, beam)?;
        t.set_context_graph(hints);
        t.push(pcm);
        t.finish();
        let text = join(t.by_ref().flatten());
        Ok(Heard { text, language: language.to_string(), score: t.score() })
    }

    fn odds(&self, pcm: &[f32], languages: &[&str]) -> Vec<f32> {
        let even = vec![1.0 / languages.len() as f32; languages.len()];
        let Some(detector) = self.detector.as_ref().filter(|_| languages.len() > 1) else {
            return even;
        };
        let Some(speech) = detector.speech(pcm).filter(|s| !s.is_empty()) else {
            return even;
        };
        let all = detector.predict_parallel(&speech, Mode::Fast);
        let of = |l: &&str| detector.languages().iter().position(|d| d == l).map_or(0.0, |i| all[i]);
        let odds: Vec<f32> = languages.iter().map(of).collect();
        let sum: f32 = odds.iter().sum();
        if sum > 0.0 { odds.iter().map(|p| p / sum).collect() } else { even }
    }
}

/// The model's code for a requested language: "pl", "PL" and "pl-PL" all mean "pl".
fn supported<'a>(languages: &[&'a str], asked: &str) -> Result<&'a str, String> {
    let find = |l: &str| languages.iter().find(|c| c.eq_ignore_ascii_case(l)).copied();
    let base = asked.split(['-', '_']).next().unwrap_or(asked);
    find(asked)
        .or_else(|| find(base))
        .ok_or_else(|| format!("language {asked:?} is not supported, only: {}", languages.join(", ")))
}

fn candidates<'a>(languages: &[&'a str], spoken: &'a [String], asked: Option<&str>) -> Result<Vec<&'a str>, String> {
    let spoken = spoken.iter().map(String::as_str);
    let Some(asked) = asked.map(str::trim).filter(|l| !l.is_empty()) else {
        return Ok(spoken.collect());
    };
    let asked = supported(languages, asked)?;
    if !spoken.clone().any(|l| l == asked) {
        return Ok(vec![asked]);
    }
    Ok(std::iter::once(asked).chain(spoken.filter(|l| *l != asked)).collect())
}

fn best(heard: Vec<Heard>, odds: &[f32]) -> Result<Heard, usize> {
    let prior = |i: usize| {
        let bonus = if i == 0 { ASKED_LANGUAGE_BONUS } else { 0.0 };
        DETECTOR_WEIGHT * odds[i].clamp(0.001, 0.999).ln() + bonus
    };
    let with_text = heard.into_iter().enumerate().filter(|(_, h)| !h.text.is_empty());
    match with_text.max_by(|(i, a), (j, b)| (a.score + prior(*i)).total_cmp(&(b.score + prior(*j)))) {
        Some((_, heard)) => Ok(heard),
        None => Err((0..odds.len()).max_by(|i, j| prior(*i).total_cmp(&prior(*j))).unwrap_or(0)),
    }
}

fn join(words: impl Iterator<Item = Word>) -> String {
    let mut text = String::new();
    for w in words {
        if !w.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&w.text);
    }
    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGUAGES: [&str; 6] = ["en", "ru", "uk", "pl", "cs", "sk"];

    fn spoken() -> Vec<String> {
        vec!["pl".into(), "en".into()]
    }

    fn heard(text: &str, language: &str, score: f32) -> Heard {
        Heard { text: text.into(), language: language.into(), score }
    }

    #[test]
    fn joins_words() {
        let w = |t: &str, join| Word { text: t.into(), start: 0.0, end: 0.0, join };
        assert_eq!(join([w("Włącz", false), w("światło", false), w(".", true)].into_iter()), "Włącz światło.");
        assert_eq!(join([].into_iter()), "");
    }

    #[test]
    fn tries_the_asked_language_first() {
        let spoken = spoken();
        let of = |asked| candidates(&LANGUAGES, &spoken, asked);
        assert_eq!(of(None).unwrap(), ["pl", "en"]);
        assert_eq!(of(Some(" ")).unwrap(), ["pl", "en"]);
        assert_eq!(of(Some("pl-PL")).unwrap(), ["pl", "en"]);
        assert_eq!(of(Some("EN_us")).unwrap(), ["en", "pl"]);
        assert_eq!(of(Some("cs")).unwrap(), ["cs"]);
        assert!(of(Some("de")).unwrap_err().contains("not supported"));
    }

    #[test]
    fn an_empty_transcript_loses() {
        let picked = best(vec![heard("", "pl", 0.0), heard("Stop.", "en", -9.0)], &[0.99, 0.01]);
        assert_eq!(picked.unwrap().language, "en");
    }

    #[test]
    fn the_detector_outweighs_a_close_score() {
        let pair = |pl, en| vec![heard("Włącz Epson.", "pl", pl), heard("Launch Epson.", "en", en)];
        assert_eq!(best(pair(-6.0, -4.0), &[0.9, 0.1]).unwrap().language, "pl");
        assert_eq!(best(pair(-4.0, -6.0), &[0.02, 0.98]).unwrap().language, "en");
        assert_eq!(best(pair(-20.0, -4.0), &[0.9, 0.1]).unwrap().language, "en");
    }

    #[test]
    fn an_even_detector_leaves_the_asked_language() {
        let pair = vec![heard("Stop.", "pl", -1.0), heard("Stop.", "en", -1.0)];
        assert_eq!(best(pair, &[0.5, 0.5]).unwrap().language, "pl");
    }

    #[test]
    fn nothing_heard_names_the_likeliest_language() {
        let nothing = || vec![heard("", "pl", 0.0), heard("", "en", 0.0)];
        assert_eq!(best(nothing(), &[0.5, 0.5]).unwrap_err(), 0);
        assert_eq!(best(nothing(), &[0.01, 0.99]).unwrap_err(), 1);
    }
}
