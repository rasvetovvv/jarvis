use crate::store::Result;
use std::time::{Duration, Instant};

pub struct ActionBudget {
    started: Instant,
    total: usize,
    navigation: usize,
}
impl Default for ActionBudget {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            total: 0,
            navigation: 0,
        }
    }
}
impl ActionBudget {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn claim(&mut self, name: &str) -> Result<()> {
        if self.started.elapsed() >= Duration::from_secs(90) {
            return Err("Команду зупинено: минуло 90 секунд. Можете попросити продовжити.".into());
        }
        self.total += 1;
        if matches!(
            name,
            "pc_scroll"
                | "pc_hotkey"
                | "browser_scroll"
                | "browser_press"
                | "browser_click"
                | "pc_click"
        ) {
            self.navigation += 1;
        }
        if self.total > 40 || self.navigation > 12 {
            return Err(
                "Команду зупинено: досягнуто ліміту повторюваних дій. Можете попросити продовжити."
                    .into(),
            );
        }
        Ok(())
    }
}
pub fn is_stop_command(text: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let stops = [
        "стоп",
        "зупинись",
        "зупинися",
        "припини",
        "зупини",
        "stop",
        "cancel",
    ];
    words.iter().any(|w| stops.contains(&w.as_str()))
        && words.iter().all(|w| {
            stops.contains(&w.as_str())
                || [
                    "джарвіс",
                    "джарвісе",
                    "джарвис",
                    "jarvis",
                    "будь",
                    "ласка",
                    "please",
                    "усе",
                    "все",
                    "це",
                    "дію",
                    "команду",
                    "гортати",
                    "гортання",
                ]
                .contains(&w.as_str())
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stops_do_not_need_a_wake_word_and_do_not_match_negation_or_quotes() {
        for text in [
            "Стоп!",
            "Джарвіс, зупини гортання",
            "Jarvis stop please",
            "будь ласка припини",
            "зупинись",
        ] {
            assert!(is_stop_command(text), "{text}");
        }
        for text in [
            "не зупиняйся",
            "напиши слово стоп",
            "stop by the shop",
            "розкажи про гортання",
        ] {
            assert!(!is_stop_command(text), "{text}");
        }
    }
    #[test]
    fn navigation_cannot_repeat_forever_and_budget_resets() {
        let mut budget = ActionBudget::default();
        for _ in 0..12 {
            budget.claim("pc_scroll").unwrap();
        }
        assert!(budget.claim("browser_press").is_err());
        budget.reset();
        assert!(budget.claim("pc_scroll").is_ok());
        budget.started = Instant::now() - Duration::from_secs(91);
        assert!(budget.claim("browser_read").is_err());
    }
}
