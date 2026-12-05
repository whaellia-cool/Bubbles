//! MPRIS: через него панели (в том числе виджет media в Noctalia) и медиаклавиши
//! видят, что играет, и управляют плеером.

use crate::dbus::{self, Message, Value};
use crate::Event;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{mpsc::Sender, Arc, Mutex};
use std::time::Duration;

const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const NAME: &str = "org.mpris.MediaPlayer2.bubbles";

/// Команда извне.
#[derive(Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekBy(f64),
    SetPosition(String, f64),
    Volume(f64),
    Shuffle(bool),
    Loop(String),
    Quit,
}

#[derive(Clone, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub art_url: String,
}

#[derive(Clone, PartialEq)]
pub struct State {
    pub status: &'static str,
    pub loop_status: &'static str,
    pub shuffle: bool,
    pub volume: f64,
    pub position: f64,
    pub track: Option<Track>,
}

impl Default for State {
    fn default() -> Self {
        State { status: "Stopped", loop_status: "Playlist", shuffle: false, volume: 0.8, position: 0.0, track: None }
    }
}

fn micros(secs: f64) -> i64 {
    (secs * 1e6) as i64
}

fn metadata(track: &Option<Track>) -> Value {
    let Some(t) = track else { return Value::Dict(Vec::new()) };
    let mut m = vec![
        ("mpris:trackid".to_string(), Value::Path(t.id.clone())),
        ("xesam:title".to_string(), Value::str(&t.title)),
    ];
    if !t.artist.is_empty() {
        m.push(("xesam:artist".into(), Value::List(vec![t.artist.clone()])));
    }
    if !t.album.is_empty() {
        m.push(("xesam:album".into(), Value::str(&t.album)));
    }
    if t.duration > 0.0 {
        m.push(("mpris:length".into(), Value::I64(micros(t.duration))));
    }
    if !t.art_url.is_empty() {
        m.push(("mpris:artUrl".into(), Value::str(&t.art_url)));
    }
    Value::Dict(m)
}

fn properties(interface: &str, s: &State) -> Vec<(&'static str, Value)> {
    let yes = Value::Bool(true);
    match interface {
        ROOT => vec![
            ("CanQuit", yes),
            ("CanRaise", Value::Bool(false)),
            ("HasTrackList", Value::Bool(false)),
            ("Identity", Value::str("Bubbles")),
            ("DesktopEntry", Value::str("bubbles")),
            ("SupportedUriSchemes", Value::List(Vec::new())),
            ("SupportedMimeTypes", Value::List(Vec::new())),
        ],
        PLAYER => vec![
            ("PlaybackStatus", Value::str(s.status)),
            ("LoopStatus", Value::str(s.loop_status)),
            ("Shuffle", Value::Bool(s.shuffle)),
            ("Metadata", metadata(&s.track)),
            ("Volume", Value::Double(s.volume)),
            ("Position", Value::I64(micros(s.position))),
            ("Rate", Value::Double(1.0)),
            ("MinimumRate", Value::Double(1.0)),
            ("MaximumRate", Value::Double(1.0)),
            ("CanGoNext", yes.clone()),
            ("CanGoPrevious", yes.clone()),
            ("CanPlay", yes.clone()),
            ("CanPause", yes.clone()),
            ("CanSeek", yes.clone()),
            ("CanControl", yes),
        ],
        _ => Vec::new(),
    }
}

struct Writer {
    stream: UnixStream,
    serial: u32,
}

impl Writer {
    fn send(&mut self, msg: &Message) -> io::Result<u32> {
        self.serial += 1;
        self.stream.write_all(&msg.encode(self.serial))?;
        Ok(self.serial)
    }
}

pub struct Mpris {
    writer: Arc<Mutex<Writer>>,
    state: Arc<Mutex<State>>,
    updated: std::time::Instant,
}

fn open_bus() -> io::Result<UnixStream> {
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .or_else(|_| std::env::var("XDG_RUNTIME_DIR").map(|d| format!("unix:path={d}/bus")))
        .map_err(io::Error::other)?;
    for entry in address.split(';') {
        let Some(options) = entry.strip_prefix("unix:") else { continue };
        for option in options.split(',') {
            if let Some(path) = option.strip_prefix("path=") {
                return UnixStream::connect(path);
            }
            #[cfg(target_os = "linux")]
            if let Some(name) = option.strip_prefix("abstract=") {
                use std::os::linux::net::SocketAddrExt;
                let address = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
                return UnixStream::connect_addr(&address);
            }
        }
    }
    Err(io::Error::other("не найден адрес сессионной шины"))
}

fn authenticate(stream: &mut UnixStream) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self")?.uid().to_string();
    let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
    let mut line = Vec::new();
    let mut byte = [0u8];
    while !line.ends_with(b"\r\n") && line.len() < 512 {
        stream.read_exact(&mut byte)?;
        line.push(byte[0]);
    }
    if !line.starts_with(b"OK") {
        return Err(io::Error::other("шина отклонила авторизацию"));
    }
    stream.write_all(b"BEGIN\r\n")
}

/// Вызов метода самой шины с ожиданием ответа.
fn call_bus(w: &mut Writer, member: &str, signature: &str, body: Vec<u8>) -> io::Result<Message> {
    let serial = w.send(&Message {
        kind: dbus::CALL,
        path: "/org/freedesktop/DBus".into(),
        interface: "org.freedesktop.DBus".into(),
        destination: "org.freedesktop.DBus".into(),
        member: member.into(),
        signature: signature.into(),
        body,
        ..Message::default()
    })?;
    loop {
        let reply = Message::read(&mut w.stream)?;
        if reply.reply_serial == serial {
            return if reply.kind == dbus::RETURN { Ok(reply) } else { Err(io::Error::other(reply.error)) };
        }
    }
}

fn claim(w: &mut Writer, name: &str) -> io::Result<bool> {
    let mut body = Vec::new();
    dbus::put(&mut body, &Value::str(name));
    dbus::put(&mut body, &Value::U32(4)); // не вставать в очередь за именем
    Ok(call_bus(w, "RequestName", "su", body)?.args().u32() == Some(1))
}

impl Mpris {
    pub fn start(tx: Sender<Event>) -> io::Result<Self> {
        let mut stream = open_bus()?;
        let timeout = Some(Duration::from_secs(1));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        authenticate(&mut stream)?;
        let mut writer = Writer { stream, serial: 0 };
        call_bus(&mut writer, "Hello", "", Vec::new())?;
        if !claim(&mut writer, NAME)? && !claim(&mut writer, &format!("{NAME}.instance{}", std::process::id()))? {
            return Err(io::Error::other("имя MPRIS занято"));
        }
        writer.stream.set_read_timeout(None)?;
        let mut input = writer.stream.try_clone()?;
        let writer = Arc::new(Mutex::new(writer));
        let state: Arc<Mutex<State>> = Arc::default();
        let (w, s) = (writer.clone(), state.clone());
        std::thread::spawn(move || {
            while let Ok(msg) = Message::read(&mut input) {
                if msg.kind != dbus::CALL {
                    continue;
                }
                let state = s.lock().unwrap().clone();
                let (reply, command) = handle(&msg, &state);
                if msg.flags & 1 == 0 && w.lock().unwrap().send(&reply).is_err() {
                    break;
                }
                if let Some(command) = command {
                    if tx.send(Event::Remote(command)).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Mpris { writer, state, updated: std::time::Instant::now() })
    }

    /// Запоминает новое состояние и сообщает подписчикам, что изменилось.
    pub fn update(&mut self, new: State) {
        let old = std::mem::replace(&mut *self.state.lock().unwrap(), new.clone());
        let elapsed = self.updated.elapsed().as_secs_f64();
        self.updated = std::time::Instant::now();
        let before = properties(PLAYER, &old);
        let changed: Vec<(String, Value)> = properties(PLAYER, &new)
            .into_iter()
            .zip(before)
            .filter(|(a, b)| a.0 != "Position" && a.1 != b.1)
            .map(|(a, _)| (a.0.to_string(), a.1))
            .collect();
        let mut w = self.writer.lock().unwrap();
        if !changed.is_empty() {
            let mut body = Vec::new();
            dbus::put(&mut body, &Value::str(PLAYER));
            dbus::put(&mut body, &Value::Dict(changed));
            dbus::put(&mut body, &Value::List(Vec::new()));
            let _ = w.send(&signal(PROPERTIES, "PropertiesChanged", "sa{sv}as", body));
        }
        let expected = old.position + if old.status == "Playing" { elapsed } else { 0.0 };
        let same = old.track.as_ref().map(|t| &t.id) == new.track.as_ref().map(|t| &t.id);
        if same && (new.position - expected).abs() > 1.5 {
            let mut body = Vec::new();
            dbus::put(&mut body, &Value::I64(micros(new.position)));
            let _ = w.send(&signal(PLAYER, "Seeked", "x", body));
        }
    }
}

fn signal(interface: &str, member: &str, signature: &str, body: Vec<u8>) -> Message {
    Message {
        kind: dbus::SIGNAL,
        flags: 1,
        path: PATH.into(),
        interface: interface.into(),
        member: member.into(),
        signature: signature.into(),
        body,
        ..Message::default()
    }
}

/// Разбирает вызов метода: что ответить и что сделать плееру.
fn handle(msg: &Message, state: &State) -> (Message, Option<Command>) {
    let mut reply = Message {
        kind: dbus::RETURN,
        flags: 1,
        reply_serial: msg.serial,
        destination: msg.sender.clone(),
        ..Message::default()
    };
    let mut args = msg.args();
    let mut command = None;
    let ok = match (msg.interface.as_str(), msg.member.as_str()) {
        (PROPERTIES | "", "Get") => {
            let (interface, name) = (args.string().unwrap_or_default(), args.string().unwrap_or_default());
            match properties(&interface, state).into_iter().find(|p| p.0 == name) {
                Some((_, value)) => {
                    reply.signature = "v".into();
                    dbus::put_variant(&mut reply.body, &value);
                    true
                }
                None => false,
            }
        }
        (PROPERTIES | "", "GetAll") => {
            let interface = args.string().unwrap_or_default();
            let all = properties(&interface, state).into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            reply.signature = "a{sv}".into();
            dbus::put(&mut reply.body, &Value::Dict(all));
            true
        }
        (PROPERTIES, "Set") => {
            let _interface = args.string();
            let name = args.string().unwrap_or_default();
            let kind = args.signature().unwrap_or_default();
            command = match (name.as_str(), kind.as_str()) {
                ("Volume", "d") => args.f64().map(Command::Volume),
                ("Shuffle", "b") => args.u32().map(|v| Command::Shuffle(v != 0)),
                ("LoopStatus", "s") => args.string().map(Command::Loop),
                _ => None,
            };
            command.is_some()
        }
        ("org.freedesktop.DBus.Introspectable", "Introspect") => {
            reply.signature = "s".into();
            dbus::put(&mut reply.body, &Value::str(introspection(&msg.path)));
            true
        }
        ("org.freedesktop.DBus.Peer", "Ping") => true,
        (ROOT, "Raise") => true,
        (ROOT, "Quit") => {
            command = Some(Command::Quit);
            true
        }
        (PLAYER | "", member) => {
            command = match member {
                "Play" => Some(Command::Play),
                "Pause" => Some(Command::Pause),
                "PlayPause" => Some(Command::PlayPause),
                "Stop" => Some(Command::Stop),
                "Next" => Some(Command::Next),
                "Previous" => Some(Command::Previous),
                "Seek" => args.i64().map(|v| Command::SeekBy(v as f64 / 1e6)),
                "SetPosition" => args.string().zip(args.i64()).map(|(id, v)| Command::SetPosition(id, v as f64 / 1e6)),
                _ => None,
            };
            command.is_some()
        }
        _ => false,
    };
    if !ok {
        reply = Message {
            kind: dbus::ERROR,
            error: "org.freedesktop.DBus.Error.UnknownMethod".into(),
            signature: String::new(),
            body: Vec::new(),
            ..reply
        };
    }
    (reply, command)
}

fn introspection(path: &str) -> String {
    if path != PATH {
        // Промежуточные узлы пути, чтобы объект можно было найти обходом.
        let rest = PATH.strip_prefix(path.trim_end_matches('/')).unwrap_or("");
        let child = rest.trim_start_matches('/').split('/').next().unwrap_or("");
        return format!("<node><node name=\"{child}\"/></node>");
    }
    let methods = |names: &[&str]| names.iter().map(|n| format!("<method name=\"{n}\"/>")).collect::<String>();
    let props = |interface: &str| {
        properties(interface, &State::default())
            .iter()
            .map(|(name, v)| {
                let kind = match v {
                    Value::Str(_) => "s",
                    Value::Bool(_) => "b",
                    Value::I64(_) => "x",
                    Value::Double(_) => "d",
                    Value::List(_) => "as",
                    _ => "a{sv}",
                };
                let writable = matches!(*name, "Volume" | "Shuffle" | "LoopStatus");
                let access = if writable { "readwrite" } else { "read" };
                format!("<property name=\"{name}\" type=\"{kind}\" access=\"{access}\"/>")
            })
            .collect::<String>()
    };
    format!(
        "<node><interface name=\"{ROOT}\">{}{}</interface><interface name=\"{PLAYER}\">{}\
         <method name=\"Seek\"><arg type=\"x\" direction=\"in\"/></method>\
         <method name=\"SetPosition\"><arg type=\"o\" direction=\"in\"/><arg type=\"x\" direction=\"in\"/></method>\
         <signal name=\"Seeked\"><arg type=\"x\"/></signal>{}</interface></node>",
        methods(&["Raise", "Quit"]),
        props(ROOT),
        methods(&["Next", "Previous", "Pause", "PlayPause", "Stop", "Play"]),
        props(PLAYER),
    )
}
