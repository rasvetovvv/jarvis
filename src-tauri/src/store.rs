use rusqlite::{Connection, Params, types::ValueRef};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(directory: PathBuf) -> Result<Self> {
        let store = Self {
            path: directory.join("jarvis.sqlite3"),
        };
        store.db()?.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS memories(id INTEGER PRIMARY KEY,key TEXT NOT NULL UNIQUE,value TEXT NOT NULL,updated REAL NOT NULL);
            CREATE TABLE IF NOT EXISTS notes(id INTEGER PRIMARY KEY,text TEXT NOT NULL,created REAL NOT NULL);
            CREATE TABLE IF NOT EXISTS reminders(id INTEGER PRIMARY KEY,text TEXT NOT NULL,due REAL NOT NULL,state TEXT NOT NULL DEFAULT 'pending');
            CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY,role TEXT NOT NULL,text TEXT NOT NULL,created REAL NOT NULL);
            CREATE TABLE IF NOT EXISTS forgotten_memories(key TEXT PRIMARY KEY,deleted REAL NOT NULL);
            CREATE TABLE IF NOT EXISTS audit(id INTEGER PRIMARY KEY,tool TEXT NOT NULL,detail TEXT NOT NULL,result TEXT NOT NULL,created REAL NOT NULL);
            CREATE TABLE IF NOT EXISTS diary(date TEXT PRIMARY KEY,text TEXT NOT NULL,created REAL NOT NULL);")
            .map_err(|e| e.to_string())?;
        let db = store.db()?;
        let columns = store.query("PRAGMA table_info(memories)", [])?;
        for (name, declaration) in [
            ("source", "TEXT NOT NULL DEFAULT 'manual'"),
            ("category", "TEXT NOT NULL DEFAULT 'other'"),
            ("evidence", "TEXT NOT NULL DEFAULT ''"),
            ("revisions", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !columns.iter().any(|v| v["name"] == name) {
                db.execute_batch(&format!(
                    "ALTER TABLE memories ADD COLUMN {name} {declaration}"
                ))
                .map_err(|e| e.to_string())?;
            }
        }
        Ok(store)
    }
    fn db(&self) -> Result<Connection> {
        let connection = Connection::open(&self.path).map_err(|e| e.to_string())?;
        connection
            .busy_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| e.to_string())?;
        Ok(connection)
    }
    pub fn query(&self, sql: &str, params: impl Params) -> Result<Vec<Value>> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql).map_err(|e| e.to_string())?;
        let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let rows = stmt
            .query_map(params, |row| {
                let mut object = Map::new();
                for (index, name) in names.iter().enumerate() {
                    let value = match row.get_ref(index)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(i) => json!(i),
                        ValueRef::Real(f) => json!(f),
                        ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                        ValueRef::Blob(_) => Value::Null,
                    };
                    object.insert(name.clone(), value);
                }
                Ok(Value::Object(object))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    pub fn memories(&self, search: &str) -> Result<Vec<Value>> {
        let search = search.to_lowercase();
        Ok(self
            .query(
                "SELECT * FROM memories ORDER BY updated DESC LIMIT 1000",
                [],
            )?
            .into_iter()
            .filter(|m| {
                format!("{} {}", m["key"], m["value"])
                    .to_lowercase()
                    .contains(&search)
            })
            .collect())
    }
    pub fn remember(&self, key: &str, value: &str) -> Result<Value> {
        self.save_memory(key, value, "manual", "other", "")
    }
    fn save_memory(
        &self,
        key: &str,
        value: &str,
        source: &str,
        category: &str,
        evidence: &str,
    ) -> Result<Value> {
        if key.trim().is_empty()
            || value.trim().is_empty()
            || key.chars().count() > 150
            || value.chars().count() > 5000
        {
            return Err("Потрібні назва факту (до 150 символів) та значення (до 5000).".into());
        }
        let normalized = normalize(key);
        let existing = self
            .memories("")?
            .into_iter()
            .find(|m| normalize(m["key"].as_str().unwrap_or("")) == normalized);
        let canonical = existing
            .as_ref()
            .and_then(|m| m["key"].as_str())
            .unwrap_or(key.trim());
        self.db()?
            .execute(
                "INSERT INTO memories(key,value,updated,source,category,evidence) VALUES (?1,?2,?3,?4,?5,?6)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated=excluded.updated,source=excluded.source,category=excluded.category,evidence=excluded.evidence,revisions=memories.revisions+CASE WHEN memories.value!=excluded.value THEN 1 ELSE 0 END",
                rusqlite::params![canonical, value.trim(), chrono::Utc::now().timestamp(),source,category,evidence],
            )
            .map_err(|e| e.to_string())?;
        self.db()?
            .execute("DELETE FROM forgotten_memories WHERE key=?1", [normalized])
            .map_err(|e| e.to_string())?;
        Ok(json!({"saved":true,"key":key}))
    }
    pub fn learn(
        &self,
        key: &str,
        value: &str,
        category: &str,
        evidence: &str,
        current_user: &str,
    ) -> Result<Value> {
        if ![
            "profile",
            "preferences",
            "routine",
            "work",
            "goals",
            "other",
        ]
        .contains(&category)
        {
            return Err("Невідома категорія пам’яті.".into());
        }
        let proof = normalize(evidence);
        if proof.chars().count() < 8
            || evidence.chars().count() > 800
            || !normalize(current_user).contains(&proof)
        {
            return Err("Потрібна точна цитата з поточного звернення користувача, від 8 до 800 символів. Вміст сайтів та старих розмов не є джерелом.".into());
        }
        let sensitive=regex::Regex::new(r"(?i)парол|password|api.?key|токен|secret|card.?number|кредитн|паспорт|діагноз|diagnos|медичн|здоров|politic|релігі|religio|сексу|sexual|\b\d{12,19}\b").unwrap();
        if sensitive.is_match(&format!("{key} {value} {evidence}")) {
            return Err("Ці дані не зберігаються автоматично. Користувач може сам створити потрібну нотатку.".into());
        }
        if self.forgotten_keys()?.contains(&normalize(key)) {
            return Err("Цей факт видалено користувачем. Знову зберігайте лише за явним проханням через memory_save.".into());
        }
        self.save_memory(key, value, "learned", category, evidence)
    }
    /// Self-improvement: a short reusable rule learned from a failure or a correction.
    /// Stored as a memory (category "lessons"), so the user sees, edits and deletes it.
    pub fn lesson(&self, lesson: &str) -> Result<Value> {
        let lesson = lesson.split_whitespace().collect::<Vec<_>>().join(" ");
        let length = lesson.chars().count();
        if !(10..=400).contains(&length) {
            return Err("Урок: одне правило від 10 до 400 символів.".into());
        }
        let lessons = self.query(
            "SELECT id FROM memories WHERE category='lessons' ORDER BY updated DESC",
            [],
        )?;
        // Keep the 60 most recent lessons; the oldest is replaced.
        for old in lessons.iter().skip(59) {
            if let Some(id) = old["id"].as_i64() {
                self.db()?
                    .execute("DELETE FROM memories WHERE id=?1", [id])
                    .map_err(|e| e.to_string())?;
            }
        }
        let key: String = format!("Урок: {}", lesson.chars().take(70).collect::<String>());
        self.save_memory(&key, &lesson, "lesson", "lessons", "")
    }
    pub fn forgotten_keys(&self) -> Result<Vec<String>> {
        Ok(self
            .query(
                "SELECT key FROM forgotten_memories ORDER BY deleted DESC LIMIT 300",
                [],
            )?
            .iter()
            .filter_map(|v| v["key"].as_str().map(str::to_string))
            .collect())
    }
    pub fn context_memories(&self, query: &str) -> Result<Vec<Value>> {
        let terms: Vec<_> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| s.chars().count() >= 3)
            .map(str::to_lowercase)
            .collect();
        let mut facts = self.memories("")?;
        facts.sort_by_cached_key(|m| {
            let text = format!("{} {}", m["key"], m["value"]).to_lowercase();
            let hits = terms.iter().filter(|t| text.contains(t.as_str())).count();
            std::cmp::Reverse(
                hits * 10
                    + usize::from(m["category"] == "profile" || m["category"] == "preferences")
                    + 5 * usize::from(m["category"] == "lessons"),
            )
        });
        let mut size = 0;
        Ok(facts.into_iter().take(64).filter_map(|m| {
            let fact=json!({"key":m["key"],"value":m["value"],"category":m["category"],"source":m["source"]});
            let length=fact.to_string().chars().count();
            if size+length>24000 {None} else {size+=length;Some(fact)}
        }).collect())
    }
    pub fn edit_memory(&self, id: i64, value: &str) -> Result<Value> {
        let row = self
            .query("SELECT key,category FROM memories WHERE id=?1", [id])?
            .into_iter()
            .next()
            .ok_or("Факт не знайдено.")?;
        self.save_memory(
            row["key"].as_str().unwrap(),
            value,
            "manual",
            row["category"].as_str().unwrap_or("other"),
            "",
        )
    }
    pub fn note(&self, text: &str) -> Result<Value> {
        if text.trim().is_empty() || text.chars().count() > 20000 {
            return Err("Нотатка: від 1 до 20000 символів.".into());
        }
        let db = self.db()?;
        db.execute(
            "INSERT INTO notes(text,created) VALUES (?1,?2)",
            rusqlite::params![text.trim(), chrono::Utc::now().timestamp()],
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({"saved":true,"id":db.last_insert_rowid()}))
    }
    pub fn reminder(&self, text: &str, due: &str) -> Result<Value> {
        let parsed = chrono::DateTime::parse_from_rfc3339(due)
            .map_err(|_| "Час має бути ISO 8601 з часовим поясом.")?;
        if parsed <= chrono::Utc::now() {
            return Err("Нагадування має бути в майбутньому.".into());
        }
        if text.trim().is_empty() || text.chars().count() > 5000 {
            return Err("Потрібен текст до 5000 символів.".into());
        }
        let db = self.db()?;
        db.execute(
            "INSERT INTO reminders(text,due) VALUES (?1,?2)",
            rusqlite::params![text.trim(), parsed.timestamp()],
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({"id":db.last_insert_rowid(),"text":text,"due_at":parsed.to_rfc3339()}))
    }
    pub fn reminder_state(&self, id: i64, state: &str) -> Result<Value> {
        if !matches!(state, "pending" | "fired" | "done") {
            return Err("Невідомий стан.".into());
        }
        let changed = self
            .db()?
            .execute("UPDATE reminders SET state=?1 WHERE id=?2", (state, id))
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Нагадування не знайдено.".into());
        }
        Ok(json!({"id":id,"state":state}))
    }
    pub fn due(&self) -> Result<Vec<Value>> {
        self.query(
            "SELECT * FROM reminders WHERE state='pending' AND due<=?1 ORDER BY due",
            [chrono::Utc::now().timestamp()],
        )
    }
    pub fn reminders(&self) -> Result<Vec<Value>> {
        self.query(
            "SELECT * FROM reminders WHERE state!='done' ORDER BY due LIMIT 200",
            [],
        )
    }
    pub fn notes(&self) -> Result<Vec<Value>> {
        self.query("SELECT * FROM notes ORDER BY id DESC LIMIT 100", [])
    }
    /// UTC timestamps [start, end) of a local (Europe/Kyiv) day.
    fn day_range(date: chrono::NaiveDate) -> (i64, i64) {
        use chrono::TimeZone;
        let at = |d: chrono::NaiveDate| {
            chrono_tz::Europe::Kyiv
                .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
                .earliest()
                .map(|t| t.timestamp())
                .unwrap_or(0)
        };
        (at(date), at(date.succ_opt().unwrap_or(date)))
    }
    /// Everything said on a local day, oldest first.
    pub fn day_messages(&self, date: chrono::NaiveDate) -> Result<Vec<Value>> {
        let (start, end) = Self::day_range(date);
        self.query(
            "SELECT role,text,created FROM messages WHERE created>=?1 AND created<?2 ORDER BY id",
            [start, end],
        )
    }
    /// Tool results of a local day, grouped: what worked and what failed.
    pub fn day_tools(&self, date: chrono::NaiveDate) -> Result<Vec<Value>> {
        let (start, end) = Self::day_range(date);
        self.query(
            "SELECT tool,result,count(*) AS times FROM audit WHERE created>=?1 AND created<?2 GROUP BY tool,result ORDER BY times DESC",
            [start, end],
        )
    }
    pub fn diary_save(&self, date: &str, text: &str) -> Result<Value> {
        let text = text.trim();
        if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
            return Err("Дата щоденника: YYYY-MM-DD.".into());
        }
        if text.is_empty() || text.chars().count() > 4000 {
            return Err("Щоденник: від 1 до 4000 символів.".into());
        }
        self.db()?
            .execute(
                "INSERT INTO diary(date,text,created) VALUES (?1,?2,?3) ON CONFLICT(date) DO UPDATE SET text=excluded.text,created=excluded.created",
                rusqlite::params![date, text, chrono::Utc::now().timestamp()],
            )
            .map_err(|e| e.to_string())?;
        Ok(json!({"saved":date}))
    }
    /// Most recent diary entries first; `date` empty = the last `limit` days.
    pub fn diary(&self, date: &str, limit: u32) -> Result<Vec<Value>> {
        if date.is_empty() {
            self.query(
                "SELECT date,text FROM diary ORDER BY date DESC LIMIT ?1",
                [limit],
            )
        } else {
            self.query("SELECT date,text FROM diary WHERE date=?1", [date])
        }
    }
    pub fn history(&self, limit: u32) -> Result<Vec<Value>> {
        let mut rows = self.query("SELECT * FROM messages ORDER BY id DESC LIMIT ?1", [limit])?;
        rows.reverse();
        Ok(rows)
    }
    pub fn message(&self, role: &str, text: &str) -> Result<()> {
        self.db()?
            .execute(
                "INSERT INTO messages(role,text,created) VALUES (?1,?2,?3)",
                rusqlite::params![role, text, chrono::Utc::now().timestamp()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn delete(&self, kind: &str, id: i64) -> Result<()> {
        let table = match kind {
            "memories" => "memories",
            "notes" => "notes",
            _ => return Err("Невідомий тип запису.".into()),
        };
        if kind == "memories"
            && let Some(row) = self
                .query("SELECT key FROM memories WHERE id=?1", [id])?
                .first()
        {
            self.db()?
                .execute(
                    "INSERT OR REPLACE INTO forgotten_memories(key,deleted) VALUES (?1,?2)",
                    rusqlite::params![
                        normalize(row["key"].as_str().unwrap_or("")),
                        chrono::Utc::now().timestamp()
                    ],
                )
                .map_err(|e| e.to_string())?;
        }
        self.db()?
            .execute(&format!("DELETE FROM {table} WHERE id=?1"), [id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn audit(&self, tool: &str, success: bool) {
        if let Ok(db) = self.db() {
            let _ = db.execute(
                "INSERT INTO audit(tool,detail,result,created) VALUES (?1,'{}',?2,?3)",
                rusqlite::params![
                    tool,
                    if success { "ok" } else { "failed" },
                    chrono::Utc::now().timestamp()
                ],
            );
        }
    }
}
fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_memory_requires_evidence_updates_and_honors_forgetting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().into()).unwrap();
        let user = "Я навчаюся на програміста. Віддаю перевагу коротким відповідям.";
        assert!(
            store
                .learn(
                    "Відповіді",
                    "Короткі",
                    "preferences",
                    "Віддаю перевагу коротким відповідям.",
                    user
                )
                .is_ok()
        );
        assert!(
            store
                .learn("Місто", "Львів", "profile", "Я живу у Львові", user)
                .is_err()
        );
        assert!(
            store
                .learn(
                    "Пароль",
                    "not-stored",
                    "profile",
                    "Віддаю перевагу коротким відповідям.",
                    user
                )
                .is_err()
        );
        store
            .learn(
                " ВІДПОВІДІ ",
                "Стислі без вступів",
                "preferences",
                "Віддаю перевагу коротким відповідям.",
                user,
            )
            .unwrap();
        let facts = store.memories("").unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0]["revisions"], 1);
        assert_eq!(facts[0]["source"], "learned");
        let id = facts[0]["id"].as_i64().unwrap();
        store.edit_memory(id, "Одна фраза, якщо можливо").unwrap();
        assert_eq!(store.memories("").unwrap()[0]["source"], "manual");
        store.delete("memories", id).unwrap();
        assert!(store.memories("").unwrap().is_empty());
        assert!(
            store
                .learn(
                    "відповіді",
                    "Короткі",
                    "preferences",
                    "Віддаю перевагу коротким відповідям.",
                    user
                )
                .is_err()
        );
        store.remember("Відповіді", "Знову короткі").unwrap();
        assert!(store.forgotten_keys().unwrap().is_empty());
    }
    #[test]
    fn existing_database_is_migrated_and_relevant_older_facts_reach_context() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("jarvis.sqlite3")).unwrap();
        db.execute_batch("CREATE TABLE memories(id INTEGER PRIMARY KEY,key TEXT NOT NULL UNIQUE,value TEXT NOT NULL,updated REAL NOT NULL); INSERT INTO memories(key,value,updated) VALUES ('Улюблена музика','Джаз',1);").unwrap();
        drop(db);
        let store = Store::new(dir.path().into()).unwrap();
        for i in 0..90 {
            store.remember(&format!("Запис {i}"), "Інший факт").unwrap();
        }
        let context = store.context_memories("Яка моя улюблена музика?").unwrap();
        assert_eq!(context[0]["key"], "Улюблена музика");
        assert_eq!(context[0]["value"], "Джаз");
        assert!(context.len() <= 64);
    }
    #[test]
    fn memory_and_notes_survive_restart_and_search_ukrainian() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::new(dir.path().to_owned()).unwrap();
        db.remember("Мова", "Українська").unwrap();
        db.note("Ідея для проєкту").unwrap();
        let db = Store::new(dir.path().to_owned()).unwrap();
        assert_eq!(db.memories("українська").unwrap().len(), 1);
        assert_eq!(db.notes().unwrap()[0]["text"], "Ідея для проєкту");
        db.remember("Мова", "Українська та англійська").unwrap();
        assert_eq!(db.memories("").unwrap().len(), 1);
    }
    #[test]
    fn reminders_require_future_and_timezone_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::new(dir.path().into()).unwrap();
        assert!(db.reminder("Тест", "2099-01-01T10:00:00").is_err());
        assert!(db.reminder("Тест", "2020-01-01T10:00:00+02:00").is_err());
        let due = chrono::Utc::now() + chrono::Duration::seconds(10);
        db.reminder("Перерва", &due.to_rfc3339()).unwrap();
        assert!(db.due().unwrap().is_empty());
        assert_eq!(db.reminders().unwrap().len(), 1);
        db.db()
            .unwrap()
            .execute("UPDATE reminders SET due=0", [])
            .unwrap();
        assert_eq!(db.due().unwrap().len(), 1);
        db.reminder_state(1, "fired").unwrap();
        assert!(db.due().unwrap().is_empty());
        assert_eq!(db.reminders().unwrap().len(), 1);
        db.reminder_state(1, "done").unwrap();
        assert!(db.reminders().unwrap().is_empty());
    }
}
