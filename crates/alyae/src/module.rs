//! Game modules: a folder with `module.toml` naming the fields an account of the game keeps and
//! the buttons it offers. A button runs a command template, or the module's helper program which
//! speaks JSON lines: Alyae runs `helper <action>` and writes one line to its stdin
//! (`{id, name, folder, account, inputs, data_dir}`); the helper answers with lines of
//! `{"set":{...}}`, `{"status":"..."}` or `{"error":"..."}`. A `stop` line on stdin ends the game.

use crate::store::Account;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Deserialize)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub secret: bool,
    /// "text" (default), "totp" (shows the live code), "choice", "image" (a picture from `dir`)
    #[serde(default)]
    pub kind: String,
    /// for "image": the folder of pictures to pick from, in the game's data folder; Add copies a
    /// new one in, and pictures in the module's own folder of this name are copied in when
    /// missing. The value is the file's name.
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub hint: String,
    /// the value an account with this field empty gets, by the value of another field
    /// (`default_by = "role"`, `defaults = { main = "330", alt = "6" }`)
    #[serde(default)]
    pub default_by: String,
    #[serde(default)]
    pub defaults: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Input {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub hint: String,
    /// the values to pick from, when the input is a choice
    #[serde(default)]
    pub choices: Vec<String>,
    /// a role (the `role` field's value) whose launch sets this itself: the form greys it out
    /// when every chosen account has that role
    #[serde(default)]
    pub fixed_for: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Action {
    pub id: String,
    pub label: String,
    /// a command line with {field} placeholders; without one the helper runs the action
    #[serde(default)]
    pub command: String,
    /// the account counts as running while the action runs
    #[serde(default)]
    pub runs: bool,
    /// shown as the big button (Join Server)
    #[serde(default)]
    pub primary: bool,
    #[serde(default, rename = "input")]
    pub inputs: Vec<Input>,
    /// boxes of other buttons this one gets too, by key (Follow on Linux: Place ID)
    #[serde(default)]
    pub also: Vec<String>,
    /// asked before the action runs (it changes the accounts)
    #[serde(default)]
    pub confirm: String,
    /// seconds between two accounts when it runs for several (0: Alyae's usual few seconds);
    /// sign-ins want more, or the game's servers refuse the connection for a while
    #[serde(default)]
    pub gap: u64,
    /// `local = true`: only files on this computer, nothing asked of the game's servers, so it
    /// runs for every chosen account at once instead of one at a time in the queue
    #[serde(default)]
    pub local: bool,
    /// `menu = "more"`: in the More menu, with the rare and risky buttons; otherwise in the
    /// Account menu (a button on the right, Join Server or one with its own box, is in neither)
    #[serde(default)]
    pub menu: String,
    /// a line its form shows under the heading
    #[serde(default)]
    pub note: String,
}

impl Action {
    /// A button of its own on the right: the big one, or one with its own box (Follow).
    pub fn on_deck(&self) -> bool {
        self.primary || (self.inputs.len() == 1 && !self.needs_form())
    }

    /// In the More menu (else in the Account menu, when not on the right).
    pub fn in_more(&self) -> bool {
        self.menu == "more"
    }

    /// Asks for its values (or a confirmation) in a small form before running; one plain input
    /// is a box beside the button instead.
    pub fn needs_form(&self) -> bool {
        !self.confirm.is_empty()
            || (!self.primary
                && (self.inputs.len() > 1 || self.inputs.iter().any(|i| !i.choices.is_empty())))
    }
}

/// A helper action Alyae runs for all of a game's accounts every `every` seconds while the game is
/// shown; its answers fill the column `column`.
#[derive(Clone, Debug, Deserialize)]
pub struct Watch {
    pub action: String,
    pub every: u64,
    pub column: String,
    /// the colour of the dot beside a value, by how the value starts ("In game" = "#3dd68c");
    /// values matching none get a grey dot
    #[serde(default)]
    pub colors: std::collections::BTreeMap<String, String>,
    /// the account fields the helper gets (only plain fields; none declared: only the account id)
    #[serde(default)]
    pub fields: Vec<String>,
    /// at most one secret field the helper also gets, when the check cannot work without it
    #[serde(default)]
    pub secret: Option<String>,
}

impl Watch {
    /// What the helper gets of `a`: the declared plain fields and the one declared secret, nothing
    /// else (a watch runs every few seconds, so it carries as little as it can).
    pub fn account_json(
        &self,
        module: &Module,
        a: &Account,
    ) -> serde_json::Map<String, serde_json::Value> {
        let plain = self
            .fields
            .iter()
            .filter(|k| !module.is_secret(k))
            .filter_map(|k| a.fields.get(k).map(|v| (k, v)));
        let secret = self
            .secret
            .iter()
            .filter(|k| module.is_secret(k))
            .filter_map(|k| a.secrets.get(k).map(|v| (k, v)));
        plain
            .chain(secret)
            .map(|(k, v)| (k.clone(), v.clone().into()))
            .collect()
    }

    pub fn color_of(&self, value: &str) -> Option<&str> {
        self.colors
            .iter()
            .filter(|(start, _)| value.starts_with(start.as_str()))
            .max_by_key(|(start, _)| start.len())
            .map(|(_, c)| c.as_str())
    }
}

/// `[servers]`: the Servers window, the public servers of every place of the game whose place
/// is in the primary action's `place` box; a row's Join runs the primary action with that
/// server's place in `place` and its id in the `server` box.
#[derive(Clone, Debug, Deserialize)]
pub struct Servers {
    /// the helper action that lists them. Gets `{"place": box, "data_dir"}` and answers
    /// `{"places": [{"id", "name"}], "root": start place}`; gets `{"place": box, "of": place id, "data_dir"}` and
    /// answers `{"servers": [{"id", "players", "max", "ping", "fps"}], "wait": s}` (or
    /// `{"error", "wait"}`), `wait` being how long the game wants before the next list
    pub action: String,
    pub place: String,
    pub server: String,
    /// least seconds between two lists, whatever the helper says
    #[serde(default = "servers_every")]
    pub every: u64,
}

fn servers_every() -> u64 {
    5
}

/// What one run of the servers action answered.
#[derive(Debug)]
pub enum ServersAnswer {
    /// the game's places, (id, name), and its start place when known (most games refuse a
    /// direct join to any other)
    Places {
        places: Vec<(String, String)>,
        root: Option<String>,
    },
    /// one place's servers, and the seconds to wait before the next list
    List {
        place: String,
        rows: Vec<ServerRow>,
        wait: u64,
    },
    Failed {
        text: String,
        wait: u64,
    },
}

/// One server of the Servers window.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ServerRow {
    /// the place it runs (filled in by the window)
    #[serde(default)]
    pub place: String,
    pub id: String,
    #[serde(default)]
    pub players: u64,
    #[serde(default)]
    pub max: u64,
    #[serde(default)]
    pub ping: u64,
    #[serde(default)]
    pub fps: f64,
}

/// Lists the places of the game of `place` (`of` None), or the servers of the place `of`; the
/// answer arrives as one `Event::Servers`.
pub fn servers(
    module: &Module,
    s: &Servers,
    place: &str,
    of: Option<&str>,
    data_dir: &Path,
    tx: Sender<Event>,
    wake: impl Fn() + Send + 'static,
) -> Result<Child, String> {
    let (mut child, dir, helper) = spawn_helper(module, &s.action, "Servers", data_dir)?;
    let mut request = serde_json::json!({ "place": place, "data_dir": dir });
    if let Some(of) = of {
        request["of"] = of.into();
    }
    let of = of.map(String::from);
    let mut stdin = child.stdin.take().expect("piped stdin");
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    drop(stdin);
    let out = child.stdout.take().expect("piped stdout");
    std::thread::spawn(move || {
        let mut answer = ServersAnswer::Failed {
            text: "the helper sent no server list".into(),
            wait: 20,
        };
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
                answer = servers_answer(&v, of.as_deref()).unwrap_or(answer);
            }
        }
        let _ = tx.send(Event::Servers(answer));
        wake();
    });
    Ok(child)
}

/// One line of the servers action, for the place `of` (None: the places were asked for).
pub fn servers_answer(v: &serde_json::Value, of: Option<&str>) -> Option<ServersAnswer> {
    let wait = v["wait"].as_u64().unwrap_or(20);
    if let Some(e) = v["error"].as_str() {
        return Some(ServersAnswer::Failed {
            text: e.to_string(),
            wait,
        });
    }
    if let Some(list) = v["places"].as_array() {
        let places = list
            .iter()
            .filter_map(|p| {
                Some((
                    p["id"].as_str()?.to_string(),
                    p["name"].as_str().unwrap_or("").to_string(),
                ))
            })
            .collect();
        let root = v["root"].as_str().map(String::from);
        return Some(ServersAnswer::Places { places, root });
    }
    let list = v.get("servers")?;
    Some(
        match serde_json::from_value::<Vec<ServerRow>>(list.clone()) {
            Ok(mut rows) => {
                let place = of.unwrap_or_default().to_string();
                for r in &mut rows {
                    r.place.clone_from(&place);
                }
                ServersAnswer::List { place, rows, wait }
            }
            Err(e) => ServersAnswer::Failed {
                text: format!("a server list Alyae cannot read: {e}"),
                wait,
            },
        },
    )
}

/// `[build]`: a program the module's helper needs that Alyae can build itself (Roblox Linux:
/// Mocktail with Alyae's patches). `check` runs when Alyae opens and after each build; its
/// warning shows in the message bar with a button, `label`, that runs `action` in the
/// background (see `build_check` and `build`).
#[derive(Clone, Debug, Deserialize)]
pub struct Build {
    pub check: String,
    pub action: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Module {
    /// the game's id: accounts belong to it, so the Linux and Windows modules of one game share them
    pub id: String,
    pub name: String,
    /// "linux" or "windows" when the module only works there
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub description: String,
    /// helper program: a path beside module.toml, beside Alyae, or a name on PATH
    #[serde(default)]
    pub helper: String,
    /// the field an account is named after when it gets no name of its own
    #[serde(default)]
    pub title_field: String,
    #[serde(default, rename = "field")]
    pub fields: Vec<Field>,
    #[serde(default, rename = "action")]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub watch: Option<Watch>,
    /// a helper action run (and waited for) before an account is removed, to delete its files
    #[serde(default)]
    pub on_remove: String,
    /// a helper action run for every account when Alyae opens, as a running game's action:
    /// reattaches to the account's game still running from before (Alyae closing leaves the
    /// games running), or ends at once when there is none
    #[serde(default)]
    pub resume: String,
    /// a helper action that closes every game of this kind, the ones Alyae lost track of too:
    /// the "Close all games" button
    #[serde(default)]
    pub close_all: String,
    /// a helper action that nudges every running game of this kind once, so none is kicked for
    /// being idle: Anti-AFK runs it every few minutes
    #[serde(default)]
    pub anti_afk: String,
    /// a helper action that gives one running game a new frame-rate limit (input `fps`: 1 to
    /// 1000, 0 for no cap) without changing the account's FPS cap: the FPS choice
    #[serde(default)]
    pub live_fps: String,
    /// how Add account and Import fill in new accounts (`[add]`); without it Add opens the form
    #[serde(default)]
    pub add: Option<AddFlow>,
    #[serde(default)]
    pub servers: Option<Servers>,
    #[serde(default)]
    pub build: Option<Build>,
    #[serde(skip)]
    pub dir: PathBuf,
}

/// `[add]`: new accounts filled in by the helper, as an account manager's login window does.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AddFlow {
    /// run on a new account at once (a login window); the account goes when it fails or ends
    /// without the title field filled in
    #[serde(default)]
    pub action: String,
    /// Import: one new account per pasted line, the line put into this field
    #[serde(default)]
    pub import_field: String,
    /// run on the imported accounts to check them and fill in the rest; failing ones go
    #[serde(default)]
    pub import_action: String,
    #[serde(default)]
    pub import_label: String,
    /// how the imported value starts: a line with text before it (`name:value`, as Copy makes
    /// them) has the value taken from there; empty: the whole line
    #[serde(default)]
    pub import_starts: String,
    /// accounts with the same value of this field are one: a new one updates the old instead
    #[serde(default)]
    pub same: String,
}

impl Module {
    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let mut m: Module = toml::from_str(text).map_err(|e| e.to_string())?;
        if m.id.is_empty()
            || !m
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!(
                "module id '{}' must be letters, digits, - or _",
                m.id
            ));
        }
        m.dir = dir.to_path_buf();
        Ok(m)
    }

    pub fn field(&self, key: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.key == key)
    }

    /// `a`'s value of `key`, or the field's default for it when empty.
    pub fn value_of(&self, a: &Account, key: &str) -> String {
        let v = a.value(key);
        if !v.is_empty() {
            return v.to_string();
        }
        self.field(key)
            .filter(|f| !f.default_by.is_empty())
            .and_then(|f| f.defaults.get(a.value(&f.default_by)))
            .cloned()
            .unwrap_or_default()
    }

    pub fn is_secret(&self, key: &str) -> bool {
        self.field(key).is_some_and(|f| f.secret)
    }

    pub fn helper_path(&self) -> Option<PathBuf> {
        if self.helper.is_empty() {
            return None;
        }
        let exe = |p: PathBuf| {
            if cfg!(windows) {
                p.with_extension("exe")
            } else {
                p
            }
        };
        let beside_module = exe(self.dir.join(&self.helper));
        if beside_module.is_file() {
            return Some(beside_module);
        }
        let beside_alyae = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| exe(d.join(&self.helper))));
        if let Some(p) = beside_alyae.filter(|p| p.is_file()) {
            return Some(p);
        }
        Some(PathBuf::from(&self.helper))
    }
}

/// Every module in `dirs` (later ones replace earlier ones of the same id), with the problems of
/// those that did not load.
pub fn load_all(dirs: &[PathBuf]) -> (Vec<Module>, Vec<String>) {
    let mut mods: Vec<Module> = Vec::new();
    let mut problems = Vec::new();
    for root in dirs {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for dir in entries {
            let file = dir.join("module.toml");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            match Module::parse(&text, &dir) {
                Ok(m) if !m.platform.is_empty() && m.platform != std::env::consts::OS => {}
                Ok(m) => {
                    mods.retain(|o| o.id != m.id);
                    mods.push(m);
                }
                Err(e) => problems.push(format!("{}: {e}", file.display())),
            }
        }
    }
    mods.sort_by(|a, b| (a.id != "generic", &a.name).cmp(&(b.id != "generic", &b.name)));
    (mods, problems)
}

/// The command of an action: `{key}` becomes the account's value or the form's input, `{{` and
/// `}}` stay as braces. A template that is one placeholder alone (`{launch}`) is a command the
/// person wrote and is taken as it is; anywhere else a value is one quoted argument, so a name
/// or password holding `;`, `&` or quotes cannot run anything (Windows' cmd has no safe quoting
/// for `"`, `%`, `!` and `^`: a value with one of those is refused there).
pub fn fill(
    template: &str,
    account: &Account,
    inputs: &crate::store::Values,
) -> Result<String, String> {
    let lookup = |key: &str| {
        inputs
            .get(key)
            .map_or_else(|| account.value(key).to_string(), String::clone)
    };
    let whole = template.trim();
    if let Some(key) = whole.strip_prefix('{').and_then(|r| r.strip_suffix('}'))
        && !key.contains(['{', '}'])
    {
        return Ok(lookup(key));
    }
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i].replace("}}", "}"));
        rest = &rest[i + 1..];
        if let Some(r) = rest.strip_prefix('{') {
            out.push('{');
            rest = r;
            continue;
        }
        let Some(j) = rest.find('}') else {
            out.push('{');
            break;
        };
        let key = &rest[..j];
        out.push_str(&quote(&lookup(key)).ok_or_else(|| {
            format!("the value of {key} has a character a command cannot take safely")
        })?);
        rest = &rest[j + 1..];
    }
    out.push_str(&rest.replace("}}", "}"));
    Ok(out)
}

/// One shell argument holding `v` exactly.
fn quote(v: &str) -> Option<String> {
    if cfg!(windows) {
        // a backslash before the closing quote would escape it: such backslashes are doubled
        let tail = v.len() - v.trim_end_matches('\\').len();
        (!v.contains(['"', '%', '!', '^', '\n', '\r']))
            .then(|| format!("\"{v}{}\"", "\\".repeat(tail)))
    } else {
        Some(format!("'{}'", v.replace('\'', r"'\''")))
    }
}

/// What a running action tells the window.
#[derive(Debug)]
pub enum Event {
    Set {
        account: String,
        values: crate::store::Values,
    },
    Status {
        account: String,
        text: String,
    },
    Error {
        account: String,
        text: String,
    },
    Ended {
        account: String,
        action: String,
        ok: bool,
    },
    /// a watch's values, by account id
    Watch(crate::store::Values),
    /// a watch's helper could not answer
    WatchError(String),
    WatchEnded,
    /// what the Servers window's helper answered
    Servers(ServersAnswer),
    /// a line for the window's message bar (bad: shown as a problem)
    Note { text: String, bad: bool },
    /// what the module's build says it is doing (bad: it failed)
    Build { text: String, bad: bool },
    BuildEnded,
    /// the account's running game took a new frame-rate limit (0: no cap)
    LiveFps { account: String, fps: u32 },
}

pub struct Running {
    pub action: String,
    pub child: Child,
    stdin: Option<ChildStdin>,
    reader: Option<JoinHandle<()>>,
    silenced: Option<Arc<Mutex<bool>>>,
    stopping_since: Option<Instant>,
}

impl Running {
    /// a plain command (no helper to report its end)
    pub fn is_command(&self) -> bool {
        self.stdin.is_none()
    }

    /// When Stop was first asked of this helper, if it has been asked.
    pub fn stopping_since(&self) -> Option<Instant> {
        self.stopping_since
    }

    /// Asks the helper to stop its game; a plain command is killed.
    pub fn stop(&mut self) {
        match self.stdin.as_mut() {
            Some(s) => {
                self.stopping_since.get_or_insert_with(Instant::now);
                let _ = s.write_all(b"stop\n").and_then(|_| s.flush());
            }
            None => {
                let _ = self.child.kill();
            }
        }
    }

    /// Waits briefly for the stdout reader thread to finish draining buffered lines after the
    /// helper exited, then stops it from sending a stale `Ended` if a child kept stdout open.
    pub fn finish_pipe(&mut self, wait: Duration) {
        if let Some(h) = self.reader.as_ref() {
            let until = Instant::now() + wait;
            while !h.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if let Some(s) = &self.silenced {
            *s.lock().unwrap_or_else(|e| e.into_inner()) = true;
        }
    }

    pub fn is_silenced(&self) -> bool {
        self.silenced
            .as_ref()
            .is_some_and(|s| *s.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[cfg(windows)]
fn shell(cmd: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("cmd");
    // cmd parses its own command line: quotes in `cmd` must reach it unescaped. With /S and the
    // whole line in one more pair of quotes, cmd drops exactly that pair and keeps the rest as
    // written (without /S, a line starting with a quote loses its first and last quotes)
    c.raw_arg(format!("/S /C \"{cmd}\""));
    no_console(&mut c);
    c
}

#[cfg(not(windows))]
fn shell(cmd: &str) -> Command {
    let mut c = Command::new("sh");
    c.arg("-c").arg(cmd);
    c
}

/// A console program started from the window gets no console window of its own on Windows.
fn no_console(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = c;
}

/// What the helper gets of an account: its fields and secrets, empty ones with a default filled in.
fn account_json(module: &Module, a: &Account) -> serde_json::Map<String, serde_json::Value> {
    let mut out: serde_json::Map<String, serde_json::Value> = a
        .fields
        .iter()
        .chain(a.secrets.iter())
        .map(|(k, v)| (k.clone(), v.clone().into()))
        .collect();
    for f in module.fields.iter().filter(|f| !f.default_by.is_empty()) {
        let v = module.value_of(a, &f.key);
        if !v.is_empty() {
            out.insert(f.key.clone(), v.into());
        }
    }
    out
}

/// Alyae's Browser setting: helpers send the default system browser's identity instead of
/// Alyae's own (ALYAE_BROWSER=system).
pub static SYSTEM_BROWSER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The module's helper started for `action`, with its data folder.
fn spawn_helper(
    module: &Module,
    action: &str,
    label: &str,
    data_dir: &Path,
) -> Result<(Child, PathBuf, PathBuf), String> {
    let helper = module
        .helper_path()
        .ok_or_else(|| format!("{} has no helper for '{label}'", module.name))?;
    let dir = data_dir.join("games").join(&module.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&helper);
    no_console(&mut cmd);
    if SYSTEM_BROWSER.load(std::sync::atomic::Ordering::Relaxed) {
        cmd.env("ALYAE_BROWSER", "system");
    }
    let child = cmd
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // the helper's own messages (and Mocktail's, through it) land in Alyae's log
        .stderr(crate::log::file().map_or_else(Stdio::null, Stdio::from))
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", helper.display()))?;
    Ok((child, dir, helper))
}

fn request_json(
    module: &Module,
    account: &Account,
    inputs: &crate::store::Values,
    dir: &Path,
) -> serde_json::Value {
    serde_json::json!({
        "id": account.id,
        "name": account.name,
        // the name of the account's own folder (and game copy): its number as a Roman numeral
        "folder": crate::store::numeral(account.number),
        "account": account_json(module, account),
        "inputs": inputs,
        "data_dir": dir,
    })
}

/// Runs the helper's `action` for `account` and waits for it to end, for short actions (the
/// module's `on_remove`, `close_all`, `anti_afk`, `live_fps`): Ok holds its last status line, if
/// it said one; its errors are joined into the Err.
pub fn run_and_wait(
    module: &Module,
    action: &str,
    account: &Account,
    inputs: &crate::store::Values,
    data_dir: &Path,
) -> Result<Option<String>, String> {
    let (mut child, dir, helper) = spawn_helper(module, action, action, data_dir)?;
    let request = request_json(module, account, inputs, &dir);
    // stdin closes after the request: the helper sees no more lines
    let mut stdin = child.stdin.take().expect("piped stdin");
    let sent = stdin.write_all(format!("{request}\n").as_bytes());
    drop(stdin);
    let out = child.stdout.take().expect("piped stdout");
    let (mut errors, mut said) = (Vec::new(), None);
    for v in BufReader::new(out)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
    {
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            errors.push(e.to_string());
        } else if let Some(t) = v.get("status").and_then(|t| t.as_str()) {
            said = Some(t.to_string());
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    sent.map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    if !status.success() {
        return Err(format!("{} '{action}' failed ({status})", helper.display()));
    }
    Ok(said)
}

/// Runs the `[build]` check and waits for it: Some(warning, built) when the program is not the
/// build the module needs, `built` when that build is finished and only its install is left.
pub fn build_check(
    module: &Module,
    b: &Build,
    data_dir: &Path,
) -> Result<Option<(String, bool)>, String> {
    let (mut child, dir, helper) = spawn_helper(module, &b.check, &b.label, data_dir)?;
    let request = serde_json::json!({ "module_dir": module.dir, "data_dir": dir });
    let mut stdin = child.stdin.take().expect("piped stdin");
    let sent = stdin.write_all(format!("{request}\n").as_bytes());
    drop(stdin);
    let out = child.stdout.take().expect("piped stdout");
    let (mut errors, mut warning) = (Vec::new(), None);
    for v in BufReader::new(out)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
    {
        if let Some(e) = v["error"].as_str() {
            errors.push(e.to_string());
        } else if let Some(w) = v["warn"].as_str() {
            warning = Some((w.to_string(), v["built"].as_bool() == Some(true)));
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    sent.map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    if !status.success() {
        return Err(format!(
            "{} '{}' failed ({status})",
            helper.display(),
            b.check
        ));
    }
    Ok(warning)
}

/// Starts the `[build]` action; its status lines and errors arrive as `Event::Build`, then
/// `Event::BuildEnded`. `Running::stop` asks it to end.
pub fn build(
    module: &Module,
    b: &Build,
    data_dir: &Path,
    tx: Sender<Event>,
    wake: impl Fn() + Send + 'static,
) -> Result<Running, String> {
    let (mut child, dir, helper) = spawn_helper(module, &b.action, &b.label, data_dir)?;
    let request = serde_json::json!({ "module_dir": module.dir, "data_dir": dir });
    let mut stdin = child.stdin.take().expect("piped stdin");
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .and_then(|_| stdin.flush())
        .map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    let out = child.stdout.take().expect("piped stdout");
    std::thread::spawn(move || {
        for v in BufReader::new(out)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
        {
            let (text, bad) = match (v["status"].as_str(), v["error"].as_str()) {
                (Some(t), _) => (t, false),
                (_, Some(e)) => (e, true),
                _ => continue,
            };
            let _ = tx.send(Event::Build {
                text: text.to_string(),
                bad,
            });
            wake();
        }
        let _ = tx.send(Event::BuildEnded);
        wake();
    });
    Ok(Running {
        action: b.action.clone(),
        child,
        stdin: Some(stdin),
        reader: None,
        silenced: None,
        stopping_since: None,
    })
}

/// Runs the module's watch once for `accounts`; its values arrive as one `Event::Watch`, then
/// `Event::WatchEnded`. `now`: the user just picked these accounts, so the helper checks them
/// fully at once instead of in their turn.
pub fn watch(
    module: &Module,
    w: &Watch,
    accounts: &[&Account],
    now: bool,
    data_dir: &Path,
    tx: Sender<Event>,
    wake: impl Fn() + Send + 'static,
) -> Result<Child, String> {
    let (mut child, dir, helper) = spawn_helper(module, &w.action, &w.column, data_dir)?;
    let list: Vec<serde_json::Value> = accounts
        .iter()
        .map(|a| serde_json::json!({ "id": a.id, "account": w.account_json(module, a) }))
        .collect();
    let request = serde_json::json!({ "accounts": list, "now": now, "data_dir": dir });
    // stdin closes here: a watch answers once and ends
    let mut stdin = child.stdin.take().expect("piped stdin");
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    drop(stdin);
    let out = child.stdout.take().expect("piped stdout");
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if let Some(map) = v.get("watch").and_then(|m| m.as_object()) {
                let values = map
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect();
                let _ = tx.send(Event::Watch(values));
                wake();
            } else if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
                let _ = tx.send(Event::WatchError(e.to_string()));
                wake();
            }
        }
        let _ = tx.send(Event::WatchEnded);
        wake();
    });
    Ok(child)
}

/// Starts `action` for `account`; its output arrives as events on `tx` (and `wake` is called so
/// the window redraws). None: a short command that reports its end as an event.
pub fn start(
    module: &Module,
    action: &Action,
    account: &Account,
    inputs: &crate::store::Values,
    data_dir: &Path,
    tx: Sender<Event>,
    wake: impl Fn() + Send + 'static,
) -> Result<Option<Running>, String> {
    let id = account.id.clone();
    if !action.command.is_empty() {
        let cmd = fill(&action.command, account, inputs)?;
        let mut child = shell(&cmd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot run the command: {e}"))?;
        if !action.runs {
            let act = action.id.clone();
            std::thread::spawn(move || {
                let ok = child.wait().is_ok_and(|s| s.success());
                let _ = tx.send(Event::Ended {
                    account: id,
                    action: act,
                    ok,
                });
                wake();
            });
            return Ok(None);
        }
        return Ok(Some(Running {
            action: action.id.clone(),
            child,
            stdin: None,
            reader: None,
            silenced: None,
            stopping_since: None,
        }));
    }
    let (mut child, dir, helper) = spawn_helper(module, &action.id, &action.label, data_dir)?;
    let request = request_json(module, account, inputs, &dir);
    let mut stdin = child.stdin.take();
    if let Some(s) = stdin.as_mut() {
        s.write_all(format!("{request}\n").as_bytes())
            .and_then(|_| s.flush())
            .map_err(|e| format!("{} did not take the request: {e}", helper.display()))?;
    }
    let out = child.stdout.take().expect("piped stdout");
    let act = action.id.clone();
    let silenced = Arc::new(Mutex::new(false));
    let silenced_bg = Arc::clone(&silenced);
    let reader = std::thread::spawn(move || {
        let mut ok = true;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            let ev = if let Some(set) = v.get("set").and_then(|s| s.as_object()) {
                let values = set
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect();
                Event::Set {
                    account: id.clone(),
                    values,
                }
            } else if let Some(t) = v.get("status").and_then(|s| s.as_str()) {
                Event::Status {
                    account: id.clone(),
                    text: t.to_string(),
                }
            } else if let Some(t) = v.get("error").and_then(|s| s.as_str()) {
                ok = false;
                Event::Error {
                    account: id.clone(),
                    text: t.to_string(),
                }
            } else if let Some(t) = v.get("warn").and_then(|s| s.as_str()) {
                Event::Note {
                    text: t.to_string(),
                    bad: true,
                }
            } else {
                continue;
            };
            let guard = silenced_bg.lock().unwrap_or_else(|e| e.into_inner());
            if *guard {
                return;
            }
            let _ = tx.send(ev);
            drop(guard);
            wake();
        }
        let guard = silenced_bg.lock().unwrap_or_else(|e| e.into_inner());
        if *guard {
            return;
        }
        let _ = tx.send(Event::Ended {
            account: id,
            action: act,
            ok,
        });
        drop(guard);
        wake();
    });
    Ok(Some(Running {
        action: action.id.clone(),
        child,
        stdin,
        reader: Some(reader),
        silenced: Some(silenced),
        stopping_since: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value cannot add a command of its own; a template that is one field is the person's
    /// An empty FPS cap takes the role's from the module file; no role, no cap of Alyae's.
    #[test]
    fn empty_field_takes_its_default() {
        let m = Module::parse(
            r#"
id = "g"
name = "G"
[[field]]
key = "role"
label = "Role"
[[field]]
key = "fps"
label = "FPS"
default_by = "role"
defaults = { main = "330", alt = "6" }
"#,
            Path::new("."),
        )
        .unwrap();
        let mut a = Account::default();
        assert_eq!(m.value_of(&a, "fps"), "");
        assert!(!account_json(&m, &a).contains_key("fps"));
        a.fields.insert("role".into(), "alt".into());
        assert_eq!(account_json(&m, &a)["fps"], "6");
        a.fields.insert("fps".into(), "60".into());
        assert_eq!(m.value_of(&a, "fps"), "60");
    }

    /// The Roblox buttons by menu: on the right (Join Server, Follow), the Account menu (the
    /// everyday ones), the More menu (rare, or changing the account on Roblox's side).
    #[test]
    fn roblox_buttons_by_menu() {
        for file in ["roblox-linux", "roblox-windows"] {
            let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../modules")).join(file);
            let m = Module::parse(
                &std::fs::read_to_string(dir.join("module.toml")).unwrap(),
                &dir,
            )
            .unwrap();
            let labels = |f: &dyn Fn(&Action) -> bool| -> Vec<&str> {
                m.actions
                    .iter()
                    .filter(|a| f(a))
                    .map(|a| a.label.as_str())
                    .collect()
            };
            assert_eq!(
                labels(&|a| a.on_deck()),
                ["Join Server", "Follow"],
                "{file}"
            );
            assert_eq!(
                labels(&|a| !a.on_deck() && !a.in_more()),
                [
                    "Refresh",
                    "Log in",
                    "Open in browser",
                    "Settings",
                    "Friends"
                ],
                "{file}"
            );
            let mut more = labels(&|a| !a.on_deck() && a.in_more());
            more.sort_unstable();
            let mut expected = vec![
                "Change password",
                "Log out",
                "Reset files",
                "Sign out everywhere",
                "Unblock everyone",
                "Who can join",
            ];
            if file == "roblox-linux" {
                expected.push("Update Roblox");
                expected.sort_unstable();
            }
            assert_eq!(more, expected, "{file}");
        }
    }

    /// On Windows a value ending in a backslash keeps its closing quote.
    #[cfg(windows)]
    #[test]
    fn trailing_backslash_is_doubled() {
        assert_eq!(quote(r"C:\dir\").as_deref(), Some(r#""C:\dir\\""#));
        assert_eq!(quote(r"C:\dir").as_deref(), Some(r#""C:\dir""#));
    }

    /// own command, taken as written.
    #[cfg(unix)]
    #[test]
    fn values_are_one_argument() {
        let mut a = Account::default();
        let evil = "x'; echo owned; '";
        a.fields.insert("login".into(), evil.into());
        a.fields
            .insert("launch".into(), "steam steam://rungameid/1".into());
        let none = Default::default();
        assert_eq!(
            fill("{launch}", &a, &none).unwrap(),
            "steam steam://rungameid/1"
        );
        let cmd = fill("printf %s {login}", &a, &none).unwrap();
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), evil);
    }

    #[test]
    fn parse_and_fill() {
        let m = Module::parse(
            r#"
id = "generic"
name = "Any game"
title_field = "login"
[[field]]
key = "login"
label = "Login"
[[field]]
key = "password"
label = "Password"
secret = true
[[action]]
id = "play"
label = "Launch"
command = "run {login} {{x}} {place}"
runs = true
[[action.input]]
key = "place"
label = "Place"
"#,
            Path::new("/m"),
        )
        .unwrap();
        assert!(m.is_secret("password") && !m.is_secret("login"));
        assert_eq!(m.actions[0].inputs[0].key, "place");
        let mut a = Account::default();
        a.fields.insert("login".into(), "me".into());
        let mut inputs = crate::store::Values::new();
        inputs.insert("place".into(), "42".into());
        let quoted = if cfg!(windows) {
            "run \"me\" {x} \"42\""
        } else {
            "run 'me' {x} '42'"
        };
        assert_eq!(fill(&m.actions[0].command, &a, &inputs).unwrap(), quoted);
        assert!(Module::parse("id = \"a b\"\nname = \"x\"", Path::new("/")).is_err());
        // one plain input: a box beside the button; a choice or a confirmation: a form
        assert!(!m.actions[0].needs_form());
        let f = Module::parse(
            "id = \"x\"\nname = \"x\"\non_remove = \"forget\"\n[watch]\naction = \"p\"\nevery = 15\ncolumn = \"Online\"\n\
             [[action]]\nid = \"a\"\nlabel = \"A\"\n[[action.input]]\nkey = \"k\"\nlabel = \"K\"\nchoices = [\"1\", \"2\"]\n\
             [[action]]\nid = \"b\"\nlabel = \"B\"\nconfirm = \"Sure?\"\n",
            Path::new("/"),
        )
        .unwrap();
        assert!(f.actions.iter().all(Action::needs_form));
        assert!(m.on_remove.is_empty());
        assert_eq!(f.on_remove, "forget");
        assert_eq!(f.watch.unwrap().column, "Online");
        // the longest matching start decides a value's colour
        let w: Watch = toml::from_str(
            "action = \"p\"\nevery = 15\ncolumn = \"Online\"\n[colors]\n\"In game\" = \"#00ff00\"\n\"In\" = \"#000000\"\n",
        )
        .unwrap();
        assert_eq!(w.color_of("In game: Crossroads"), Some("#00ff00"));
        assert_eq!(w.color_of("In Studio"), Some("#000000"));
        assert_eq!(w.color_of("Offline"), None);
    }

    #[test]
    fn watch_sends_only_declared_fields() {
        let m = Module::parse(
            "id = \"x\"\nname = \"x\"\n\
             [[field]]\nkey = \"user_id\"\nlabel = \"U\"\n\
             [[field]]\nkey = \"username\"\nlabel = \"N\"\n\
             [[field]]\nkey = \"cookie\"\nlabel = \"C\"\nsecret = true\n\
             [[field]]\nkey = \"password\"\nlabel = \"P\"\nsecret = true\n\
             [watch]\naction = \"p\"\nevery = 15\ncolumn = \"Online\"\nfields = [\"user_id\", \"password\"]\n",
            Path::new("/"),
        )
        .unwrap();
        let mut a = Account::default();
        for (k, v) in [("user_id", "1"), ("username", "me")] {
            a.fields.insert(k.into(), v.into());
        }
        for (k, v) in [("cookie", "c"), ("password", "p")] {
            a.secrets.insert(k.into(), v.into());
        }
        let mut w = m.watch.clone().unwrap();
        // a secret named in `fields` is not sent: secrets only come through `secret`
        let j = w.account_json(&m, &a);
        assert_eq!(j.len(), 1);
        assert_eq!(j["user_id"], "1");
        // one declared secret is added
        w.secret = Some("cookie".into());
        let j = w.account_json(&m, &a);
        assert_eq!(j.len(), 2);
        assert_eq!(j["cookie"], "c");
        // a plain field named as the secret is not sent
        w.secret = Some("username".into());
        assert_eq!(w.account_json(&m, &a).len(), 1);
        // nothing declared: nothing sent
        w.fields.clear();
        w.secret = None;
        assert!(w.account_json(&m, &a).is_empty());
    }
}
