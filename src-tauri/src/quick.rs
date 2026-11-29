//! Local fast path: short, unambiguous commands run instantly without a GPT round trip.
//! Only whole-phrase matches qualify ("відкрий калькулятор", not "відкрий калькулятор
//! і порахуй…"), so anything richer still goes to the model.

use chrono::{Datelike, Timelike};
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
pub struct Quick {
    /// Jarvis tool to run, or None for a pure answer (time, date).
    pub tool: Option<&'static str>,
    pub args: Value,
    pub reply: String,
    /// Media keys are their own feedback; speaking over the music would be noise.
    pub speak: bool,
}

const FILLER: &[&str] = &[
    "будь", "ласка", "please", "пожалуйста", "мені", "мне", "a", "the", "ну", "зараз", "now",
];

fn normalize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\'', '’', 'ʼ', '`'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .map(str::to_string)
        .collect()
}

fn media(action: &'static str, steps: u32, reply: &str) -> Option<Quick> {
    Some(Quick {
        tool: Some("pc_media"),
        args: json!({"action":action,"steps":steps}),
        reply: reply.into(),
        speak: false,
    })
}

fn number(word: &str) -> Option<i64> {
    if let Ok(n) = word.parse::<i64>() {
        return Some(n);
    }
    Some(match word {
        "один" | "одна" | "одну" | "one" => 1,
        "два" | "дві" | "две" | "two" => 2,
        "три" | "three" => 3,
        "чотири" | "четыре" | "four" => 4,
        "пять" | "five" => 5,
        "шість" | "шесть" | "six" => 6,
        "сім" | "семь" | "seven" => 7,
        "вісім" | "восемь" | "eight" => 8,
        "девять" | "nine" => 9,
        "десять" | "ten" => 10,
        "пятнадцять" | "пятнадцать" | "fifteen" => 15,
        "двадцять" | "двадцать" | "twenty" => 20,
        "тридцять" | "тридцать" | "thirty" => 30,
        "сорок" | "forty" => 40,
        "пятдесят" | "пятьдесят" | "fifty" => 50,
        _ => return None,
    })
}

fn unit(word: &str) -> Option<i64> {
    if word.starts_with("секунд") || ["сек", "с", "second", "seconds", "sec", "s"].contains(&word)
    {
        Some(1)
    } else if word.starts_with("хвилин")
        || word.starts_with("минут")
        || ["хв", "мин", "minute", "minutes", "min", "m"].contains(&word)
    {
        Some(60)
    } else if word.starts_with("годин")
        || ["год", "час", "часа", "часов", "hour", "hours", "h"].contains(&word)
    {
        Some(3600)
    } else {
        None
    }
}

/// "5 хвилин", "1 годину 30 хвилин", "півгодини", "хвилину", "two minutes".
fn duration(words: &[String]) -> Option<i64> {
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["півгодини"] | ["пів", "години"] | ["полчаса"] | ["half", "an", "hour"] => {
            return Some(1800);
        }
        [single] if unit(single).is_some() && !single.chars().all(|c| c.is_ascii()) => {
            return unit(single); // "хвилину", "годину"
        }
        _ => {}
    }
    let mut total = 0;
    let mut i = 0;
    while i < words.len() {
        let n = number(&words[i])?;
        let u = unit(words.get(i + 1)?)?;
        total += n * u;
        i += 2;
    }
    (total > 0).then_some(total)
}

const MONTHS: [&str; 12] = [
    "січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня",
    "жовтня", "листопада", "грудня",
];
const WEEKDAYS: [&str; 7] = [
    "понеділок", "вівторок", "середа", "четвер", "пʼятниця", "субота", "неділя",
];

pub fn parse(text: &str, now: chrono::DateTime<chrono_tz::Tz>) -> Option<Quick> {
    let words = normalize(text);
    if words.is_empty() || words.len() > 7 {
        return None;
    }
    let phrase = words.join(" ");
    let p = phrase.as_str();

    // Open one of the built-in apps: exactly "<verb> <app>".
    if let [verb, target] = words.as_slice() {
        let opens = [
            "відкрий", "відкрити", "запусти", "запустити", "open", "launch", "start", "run",
            "открой", "открыть", "запустить",
        ];
        if opens.contains(&verb.as_str()) {
            let app = match target.as_str() {
                "калькулятор" | "calculator" | "calc" => Some(("calculator", "калькулятор")),
                "блокнот" | "notepad" => Some(("notepad", "Блокнот")),
                "провідник" | "проводник" | "explorer" => Some(("explorer", "Провідник")),
                "браузер" | "browser" => Some(("browser", "браузер")),
                _ => None,
            };
            if let Some((app, name)) = app {
                return Some(Quick {
                    tool: Some("pc_open_app"),
                    args: json!({"app":app}),
                    reply: format!("Відкриваю {name}."),
                    speak: true,
                });
            }
        }
    }

    match p {
        "пауза" | "на паузу" | "постав на паузу" | "постав паузу" | "поставь на паузу" | "pause"
        | "play" | "resume" | "продовж" | "продовжи" | "продовжуй" | "відтвори" | "грай"
        | "продолжи" | "играй" => return media("play_pause", 1, "Пауза / відтворення."),
        "наступний трек" | "наступна пісня" | "наступна" | "наступний" | "next" | "next track"
        | "next song" | "следующий трек" | "следующая песня" | "перемкни трек" => {
            return media("next", 1, "Наступний трек.");
        }
        "попередній трек" | "попередня пісня" | "previous track" | "previous song"
        | "предыдущий трек" | "предыдущая песня" => return media("previous", 1, "Попередній трек."),
        "гучніше" | "зроби гучніше" | "додай гучність" | "додай звук" | "louder" | "volume up"
        | "громче" | "сделай громче" => return media("volume_up", 5, "Гучніше."),
        "тихіше" | "зроби тихіше" | "зменш гучність" | "зменш звук" | "quieter" | "volume down"
        | "тише" | "сделай тише" => return media("volume_down", 5, "Тихіше."),
        "вимкни звук" | "без звуку" | "mute" | "выключи звук" => {
            return media("mute", 1, "Звук вимкнено / увімкнено.");
        }
        // Volume up also unmutes in Windows, unlike the mute toggle.
        "увімкни звук" | "unmute" | "включи звук" => return media("volume_up", 1, "Звук увімкнено."),
        "зупини фонові задачі" | "зупини фонову задачу" | "зупини стеження" | "перестань стежити"
        | "припини стежити" | "не стеж" | "stop background tasks" | "stop watching"
        | "останови фоновые задачи" | "перестань следить" => {
            return Some(Quick {
                tool: Some("background_stop"),
                args: json!({"id":0}),
                reply: "Фонові задачі зупинено.".into(),
                speak: true,
            });
        }
        "яке навантаження" | "яке навантаження процесора" | "навантаження процесора"
        | "як там компютер" | "як там пк" | "що з процесором" | "який стан пк"
        | "какая нагрузка" | "нагрузка процессора" | "cpu usage" | "how is my pc" => {
            return Some(Quick {
                tool: Some("pc_system_status"),
                args: json!({}),
                reply: String::new(), // built from the measured status
                speak: true,
            });
        }
        "котра година" | "котра зараз година" | "скільки часу" | "який час" | "what time is it"
        | "whats the time" | "который час" | "сколько времени" => {
            return Some(Quick {
                tool: None,
                args: Value::Null,
                reply: format!("Зараз {:02}:{:02}.", now.hour(), now.minute()),
                speak: true,
            });
        }
        "яке сьогодні число" | "яка сьогодні дата" | "який сьогодні день" | "what is the date"
        | "whats the date" | "какое сегодня число" => {
            return Some(Quick {
                tool: None,
                args: Value::Null,
                reply: format!(
                    "Сьогодні {} {}, {}.",
                    now.day(),
                    MONTHS[now.month0() as usize],
                    WEEKDAYS[now.weekday().num_days_from_monday() as usize]
                ),
                speak: true,
            });
        }
        _ => {}
    }

    // "постав таймер на 5 хвилин", "таймер 30 секунд", "set a timer for 10 minutes".
    let start = words
        .iter()
        .position(|w| w == "таймер" || w == "timer")
        .filter(|&i| {
            words[..i].iter().all(|w| {
                [
                    "постав", "встанови", "заведи", "запусти", "став", "set", "start", "поставь",
                    "установи",
                ]
                .contains(&w.as_str())
            })
        })?;
    let rest: Vec<String> = words[start + 1..]
        .iter()
        .filter(|w| !["на", "for", "в"].contains(&w.as_str()))
        .cloned()
        .collect();
    let seconds = duration(&rest).filter(|s| (5..=86_400).contains(s))?;
    Some(Quick {
        tool: Some("timer_start"),
        args: json!({"seconds":seconds,"label":""}),
        reply: format!(
            "Таймер на {} запущено.",
            crate::tools::duration_text(seconds)
        ),
        speak: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> chrono::DateTime<chrono_tz::Tz> {
        chrono_tz::Europe::Kyiv
            .with_ymd_and_hms(2026, 11, 28, 14, 5, 0)
            .unwrap()
    }
    fn tool(text: &str) -> Option<(&'static str, Value)> {
        parse(text, now()).and_then(|q| q.tool.map(|t| (t, q.args)))
    }

    #[test]
    fn opens_only_on_exact_short_phrases() {
        assert_eq!(
            tool("Відкрий калькулятор."),
            Some(("pc_open_app", json!({"app":"calculator"})))
        );
        assert_eq!(
            tool("open notepad please"),
            Some(("pc_open_app", json!({"app":"notepad"})))
        );
        assert_eq!(tool("відкрий калькулятор і порахуй 2+2"), None);
        assert_eq!(tool("відкрий ютуб"), None);
        assert_eq!(tool("розкажи про калькулятор"), None);
    }

    #[test]
    fn media_volume_time_and_date() {
        assert_eq!(tool("Тихіше!").unwrap().1["action"], "volume_down");
        assert_eq!(tool("постав на паузу").unwrap().1["action"], "play_pause");
        assert_eq!(tool("Наступний трек").unwrap().1["action"], "next");
        assert_eq!(tool("увімкни звук").unwrap().1["action"], "volume_up");
        assert!(!parse("гучніше", now()).unwrap().speak);
        assert_eq!(parse("Котра година?", now()).unwrap().reply, "Зараз 14:05.");
        assert_eq!(
            parse("яке сьогодні число", now()).unwrap().reply,
            "Сьогодні 28 листопада, субота."
        );
        assert_eq!(parse("тихіше розкажи щось", now()), None);
        assert_eq!(tool("Перестань стежити!").unwrap().0, "background_stop");
        assert_eq!(tool("Яке навантаження процесора?").unwrap().0, "pc_system_status");
    }

    #[test]
    fn timers_parse_digits_words_and_combinations() {
        let secs = |t: &str| tool(t).map(|(_, a)| a["seconds"].as_i64().unwrap());
        assert_eq!(secs("Постав таймер на 5 хвилин"), Some(300));
        assert_eq!(secs("таймер на пʼять хвилин"), Some(300));
        assert_eq!(secs("таймер 30 секунд"), Some(30));
        assert_eq!(secs("set a timer for 10 minutes"), Some(600));
        assert_eq!(secs("таймер на 1 годину 30 хвилин"), Some(5400));
        assert_eq!(secs("таймер на півгодини"), Some(1800));
        assert_eq!(secs("таймер на хвилину"), Some(60));
        assert_eq!(secs("таймер на 2 секунди"), None);
        assert_eq!(secs("розкажи про таймер"), None);
        assert_eq!(
            parse("таймер на 90 секунд", now()).unwrap().reply,
            "Таймер на 1 хв 30 с запущено."
        );
    }
}
