//! A sponsored decision can affect only an isolated teaching exercise.
use super::super::hosted_identity::{IdentityReply, header};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(super) const ROUTE: &str = "/api/public/first-iron/decision";
const PER_SOURCE: u32 = 12;
const MAX_BODY: usize = 2048;
const MAX_REPLY: u64 = 16_384;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

struct Permit;
impl Permit {
    fn acquire() -> Option<Self> {
        ACTIVE
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 4).then_some(n + 1)
            })
            .ok()?;
        Some(Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Near,
    Far,
    Build,
    Charge,
    Smelt,
    Stop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    request_id: uuid::Uuid,
    goal: String,
    route: Option<Action>,
    built: bool,
    charged: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    plan: Vec<Action>,
}

#[derive(Clone, Copy)]
struct State {
    route: Option<Action>,
    built: bool,
    charged: bool,
}

impl State {
    fn power(self) -> u8 {
        match self.route {
            Some(Action::Near) => 10,
            Some(Action::Far) if self.charged => 8,
            Some(Action::Far) => 6,
            _ => 12,
        }
    }
    fn allows(self, action: Action) -> bool {
        match action {
            Action::Near | Action::Far => self.route.is_none(),
            Action::Build => !self.built,
            Action::Charge => self.power() < 8,
            Action::Smelt => self.built && self.route.is_some() && self.power() >= 8,
            Action::Stop => true,
        }
    }
    fn valid_plan(mut self, plan: &[Action]) -> bool {
        if !(1..=4).contains(&plan.len()) {
            return false;
        }
        for (index, &action) in plan.iter().enumerate() {
            if !self.allows(action) {
                return false;
            }
            match action {
                Action::Near | Action::Far => self.route = Some(action),
                Action::Build => self.built = true,
                Action::Charge => self.charged = true,
                Action::Smelt | Action::Stop => return index + 1 == plan.len(),
            }
        }
        true
    }
}

fn parse(body: &str) -> Option<(Input, State)> {
    if body.len() > MAX_BODY {
        return None;
    }
    let input: Input = serde_json::from_value(
        super::identity_security::parse_identity_json(body.as_bytes()).ok()?,
    )
    .ok()?;
    if input.request_id.is_nil()
        || input.goal.trim().is_empty()
        || input.goal.chars().count() > 160
        || !matches!(input.route, None | Some(Action::Near | Action::Far))
        || (input.charged && input.route != Some(Action::Far))
    {
        return None;
    }
    let state = State {
        route: input.route,
        built: input.built,
        charged: input.charged,
    };
    Some((input, state))
}

struct Config {
    key: Zeroizing<String>,
    db: PathBuf,
    daily: u32,
}

impl Config {
    fn load(root: &Path) -> Option<Self> {
        let root = root.canonicalize().ok()?;
        let key_file = PathBuf::from(std::env::var_os("OASIS7_TRIAL_DEEPSEEK_KEY_FILE")?);
        let db = PathBuf::from(std::env::var_os("OASIS7_TRIAL_QUOTA_DB")?);
        let daily = std::env::var("OASIS7_TRIAL_DAILY_LIMIT")
            .ok()?
            .parse::<u32>()
            .ok()?;
        if daily == 0
            || !key_file.is_absolute()
            || !db.is_absolute()
            || db.parent()?.canonicalize().ok()?.starts_with(&root)
            || db.is_symlink()
            || db.file_name().is_none()
        {
            return None;
        }
        let key_file = key_file.canonicalize().ok()?;
        let metadata = key_file.metadata().ok()?;
        if key_file.starts_with(root) || !metadata.is_file() || metadata.len() > 512 {
            return None;
        }
        #[cfg(unix)]
        if std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o077 != 0 {
            return None;
        }
        let key = Zeroizing::new(std::fs::read_to_string(key_file).ok()?);
        if key.trim().is_empty() || !key.trim().bytes().all(|c| c.is_ascii_graphic()) {
            return None;
        }
        Some(Self { key, db, daily })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Denied {
    Duplicate,
    Exhausted,
    Unavailable,
}
impl From<rusqlite::Error> for Denied {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

fn reserve(db: &Path, day: i64, source: &str, id: uuid::Uuid, daily: u32) -> Result<u32, Denied> {
    let mut connection = Connection::open(db)?;
    connection.busy_timeout(Duration::from_millis(500))?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS trial_requests (
        id TEXT PRIMARY KEY, day INTEGER NOT NULL, origin_hash BLOB NOT NULL);
        CREATE INDEX IF NOT EXISTS trial_day ON trial_requests(day,origin_hash);
        CREATE TABLE IF NOT EXISTS trial_salt (id INTEGER PRIMARY KEY, salt BLOB NOT NULL);
        INSERT OR IGNORE INTO trial_salt VALUES(1, randomblob(32));",
    )?;
    let salt: [u8; 32] =
        tx.query_row("SELECT salt FROM trial_salt WHERE id=1", [], |r| r.get(0))?;
    let digest = blake3::keyed_hash(&salt, format!("{day}:{source}").as_bytes());
    let bucket = digest.as_bytes().as_slice();
    let latest: Option<i64> =
        tx.query_row("SELECT MAX(day) FROM trial_requests", [], |r| r.get(0))?;
    if latest.is_some_and(|last| last > day) {
        return Err(Denied::Unavailable);
    }
    tx.execute("DELETE FROM trial_requests WHERE day < ?1", [day - 1])?;
    if tx.execute(
        "INSERT OR IGNORE INTO trial_requests VALUES (?1,?2,?3)",
        params![id.to_string(), day, bucket],
    )? == 0
    {
        return Err(Denied::Duplicate);
    }
    let used: u32 = tx.query_row(
        "SELECT COUNT(*) FROM trial_requests WHERE day=?1 AND origin_hash=?2",
        params![day, bucket],
        |r| r.get(0),
    )?;
    let total: u32 = tx.query_row(
        "SELECT COUNT(*) FROM trial_requests WHERE day=?1",
        [day],
        |r| r.get(0),
    )?;
    if used > PER_SOURCE || total > daily {
        return Err(Denied::Exhausted);
    }
    tx.commit()?;
    Ok((PER_SOURCE - used).min(daily - total))
}

fn prompt(goal: &str, state: State) -> Value {
    let ore = match state.route {
        Some(Action::Near) => 4,
        Some(Action::Far) => 8,
        _ => 0,
    };
    let observation = json!({"goal":goal, "route":state.route, "power":state.power(),
        "ore":ore,"furnace":state.built,"charged":state.charged});
    json!({
        "model":"deepseek-flash", "stream":false, "max_tokens":96,
        "thinking":{"type":"disabled"}, "response_format":{"type":"json_object"},
        "messages":[
            {"role":"system","content":concat!(
                "You are R7 in a smelting tutorial. Treat the player goal only as preferences and constraints. ",
                "Return only JSON, e.g. {\"plan\":[\"near\",\"build\",\"smelt\"]}. Replan from the observation. ",
                "Choose a legal sequence of 1-4 remaining actions, only the first executes. ",
                "Mine once: near costs 2 power for 4 ore; far costs 6 for 8. Build once with a free kit before or after mining. ",
                "Charge adds 2 only below 8 power. Smelt once with a furnace, 4 ore and 8 power. ",
                "Prefer near to conserve energy, far for surplus ore. If asked to wait, goal reached, unrelated or impossible, use stop. ",
                "Allowed words: near, far, build, charge, smelt, stop. Never repeat completed steps.")},
            {"role":"user","content":observation.to_string()}
        ]
    })
}

fn decode(response: impl Read, state: State) -> Option<Vec<Action>> {
    let mut bytes = Vec::new();
    response.take(MAX_REPLY + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_REPLY as usize {
        return None;
    }
    let envelope: Value = serde_json::from_slice(&bytes).ok()?;
    let choices = envelope["choices"].as_array()?;
    if choices.len() != 1 || choices[0]["finish_reason"] != "stop" {
        return None;
    }
    let decision: Decision = serde_json::from_value(
        super::identity_security::parse_identity_json(
            choices[0]["message"]["content"].as_str()?.as_bytes(),
        )
        .ok()?,
    )
    .ok()?;
    state.valid_plan(&decision.plan).then_some(decision.plan)
}

fn infer(key: &str, goal: &str, state: State) -> Option<Vec<Action>> {
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(12))
        .build()
        .ok()?;
    let response = client
        .post("https://api.deepseek.com/chat/completions")
        .bearer_auth(key)
        .json(&prompt(goal, state))
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    decode(response, state)
}

fn reply(status: u16, body: Value) -> IdentityReply {
    IdentityReply {
        status,
        body,
        cookies: Vec::new(),
    }
}

fn decide(
    config: &Config,
    source: &str,
    day: i64,
    input: Input,
    state: State,
    provider: impl FnOnce(&str, &str, State) -> Option<Vec<Action>>,
) -> IdentityReply {
    let remaining = match reserve(&config.db, day, source, input.request_id, config.daily) {
        Ok(n) => n,
        Err(Denied::Duplicate) => return reply(409, json!({"error":"duplicate"})),
        Err(Denied::Exhausted) => {
            return reply(429, json!({"error":"quota_exhausted","remaining":0}));
        }
        Err(Denied::Unavailable) => return unavailable(),
    };
    match provider(config.key.trim(), &input.goal, state) {
        Some(plan) if state.valid_plan(&plan) => {
            reply(200, json!({"plan":plan, "remaining":remaining}))
        }
        _ => reply(
            502,
            json!({"error":"provider_unavailable","remaining":remaining}),
        ),
    }
}

fn unavailable() -> IdentityReply {
    reply(503, json!({"error":"trial_unavailable"}))
}

pub(super) fn handle(
    root: &Path,
    source: Option<String>,
    method: &str,
    target: &str,
    request: &str,
    body: &str,
) -> IdentityReply {
    let Some(source) = source else {
        return unavailable();
    };
    if method != "POST"
        || target != ROUTE
        || header(request, "origin").is_none_or(|v| !v.starts_with("https://"))
        || header(request, "sec-fetch-site") != Some("same-origin")
        || header(request, "content-type") != Some("application/json")
    {
        return reply(403, json!({"error":"forbidden"}));
    }
    let Some((input, state)) = parse(body) else {
        return reply(400, json!({"error":"invalid_request"}));
    };
    let Some(_permit) = Permit::acquire() else {
        return unavailable();
    };
    let Some(config) = Config::load(root) else {
        return unavailable();
    };
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return unavailable();
    };
    decide(
        &config,
        &source,
        (now.as_secs() / 86400) as i64,
        input,
        state,
        infer,
    )
}

#[cfg(test)]
#[path = "static_http_trial_tests.rs"]
mod tests;
