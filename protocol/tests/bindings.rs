//! Contrato do fio: formato JSON e bindings TypeScript commitados em `ui/src/protocol/`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use artifactsmmo_protocol::{
    CharacterRequest, ClientMessage, CommandError, CommandResult, ControlState, Event,
    EventPayload, GoalDecision, GoalSource, PROTOCOL_VERSION, PinRequest, PinView, RunState,
    ServerMessage, SkipDuration, SkipRequest, SkipView, UnpinRequest, UnskipRequest,
};
use ts_rs::{Config, TS};

const HINT: &str = "rode UPDATE_BINDINGS=1 cargo test -p artifactsmmo-protocol";

/// Exporta todas as raízes do protocolo (WebSocket e comandos HTTP) para `dir`.
fn export_into(dir: &Path) {
    // `Config::new` ignora as variáveis TS_RS_*: a saída não depende do ambiente.
    let cfg = Config::new().with_out_dir(dir);
    ServerMessage::export_all(&cfg).expect("exportar ServerMessage");
    ClientMessage::export_all(&cfg).expect("exportar ClientMessage");
    PinRequest::export_all(&cfg).expect("exportar PinRequest");
    UnpinRequest::export_all(&cfg).expect("exportar UnpinRequest");
    SkipRequest::export_all(&cfg).expect("exportar SkipRequest");
    UnskipRequest::export_all(&cfg).expect("exportar UnskipRequest");
    CharacterRequest::export_all(&cfg).expect("exportar CharacterRequest");
    CommandResult::export_all(&cfg).expect("exportar CommandResult");
}

/// Nome -> conteúdo de todo `.ts` em `dir`; diretório ausente conta como vazio.
fn ts_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    // PERF: lê todos os arquivos inteiros na memória; daria para comparar em fluxo,
    // mas são poucas dezenas de arquivos minúsculos e isto só roda em teste.
    let Ok(entries) = fs::read_dir(dir) else {
        return BTreeMap::new();
    };
    entries
        .map(|e| e.expect("entrada de diretório").path())
        .filter(|p| p.extension().is_some_and(|x| x == "ts"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read(&p).expect("ler .ts"))
        })
        .collect()
}

#[test]
fn bindings_are_up_to_date() {
    let tmp = tempfile::tempdir().unwrap();
    export_into(tmp.path());
    let generated = ts_files(tmp.path());
    assert!(!generated.is_empty());
    let committed_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/src/protocol");

    if std::env::var("UPDATE_BINDINGS").is_ok_and(|v| v == "1") {
        fs::create_dir_all(&committed_dir).unwrap();
        for name in ts_files(&committed_dir).keys() {
            fs::remove_file(committed_dir.join(name)).unwrap();
        }
        for (name, body) in &generated {
            fs::write(committed_dir.join(name), body).unwrap();
        }
        return;
    }

    let committed = ts_files(&committed_dir);
    // Compara primeiro os nomes (pega sobra e falta), depois byte a byte.
    assert_eq!(
        generated.keys().collect::<Vec<_>>(),
        committed.keys().collect::<Vec<_>>(),
        "bindings desatualizados: {HINT}"
    );
    for (name, body) in &generated {
        assert!(committed[name] == *body, "{name} desatualizado: {HINT}");
    }
}

#[test]
fn wire_shape_is_tagged_and_numbers_are_js_safe() {
    assert_eq!(PROTOCOL_VERSION, 3);

    let m = ServerMessage::Event(Event {
        seq: 7.0,
        at: "2026-11-28T00:00:00Z".into(),
        payload: EventPayload::Log {
            character: None,
            line: "x".into(),
        },
    });
    let v = serde_json::to_value(&m).unwrap();
    assert_eq!(v["type"], "Event");
    assert_eq!(v["payload"]["kind"], "Log");
    assert_eq!(serde_json::to_value(RunState::GivenUp).unwrap(), "given_up");
    assert_eq!(serde_json::to_value(RunState::Paused).unwrap(), "paused");
    assert_eq!(serde_json::to_value(GoalDecision::Pinned).unwrap(), "pinned");
    assert_eq!(serde_json::to_value(GoalSource::Auto).unwrap(), "auto");
    assert_eq!(serde_json::to_value(GoalSource::Pinned).unwrap(), "pinned");
    assert_eq!(serde_json::to_value(SkipDuration::OneHour).unwrap(), "one_hour");
    assert_eq!(serde_json::to_value(SkipDuration::Session).unwrap(), "session");

    let control = ControlState {
        pins: vec![PinView {
            character: "Ana".into(),
            achievement: "hunter".into(),
            objective: 0,
        }],
        skips: vec![SkipView {
            character: "Bia".into(),
            achievement: "miner".into(),
            objective: 1,
            duration: SkipDuration::OneHour,
            expires_at: Some("2026-11-29T13:00:00Z".into()),
        }],
        paused: vec!["Cid".into()],
    };
    let ev = ServerMessage::Event(Event {
        seq: 8.0,
        at: "2026-11-29T12:00:00Z".into(),
        payload: EventPayload::ControlChanged {
            control: control.clone(),
        },
    });
    let ev_json = serde_json::to_value(&ev).unwrap();
    assert_eq!(ev_json["type"], "Event");
    assert_eq!(ev_json["payload"]["kind"], "ControlChanged");
    assert_eq!(ev_json["payload"]["control"]["pins"][0]["character"], "Ana");
    assert_eq!(ev_json["payload"]["control"]["skips"][0]["duration"], "one_hour");
    assert_eq!(ev_json["payload"]["control"]["paused"][0], "Cid");

    let res = CommandResult {
        ok: false,
        error: Some(CommandError {
            code: "unknown_character".into(),
            message: "Character not found".into(),
        }),
        control,
    };
    let res_json = serde_json::to_value(&res).unwrap();
    assert_eq!(res_json["ok"], false);
    assert_eq!(res_json["error"]["code"], "unknown_character");
    assert_eq!(res_json["control"]["paused"][0], "Cid");

    let pin_req: PinRequest = serde_json::from_value(serde_json::json!({
        "character": "Ana",
        "achievement": "hunter",
        "objective": null
    }))
    .unwrap();
    assert_eq!(pin_req.objective, None);
    let _unpin: UnpinRequest = serde_json::from_value(serde_json::json!({ "character": "Ana" })).unwrap();
    let _skip: SkipRequest = serde_json::from_value(serde_json::json!({
        "character": "Ana",
        "achievement": "hunter",
        "objective": 0,
        "duration": "session"
    }))
    .unwrap();
    let _unskip: UnskipRequest = serde_json::from_value(serde_json::json!({
        "character": "Ana",
        "achievement": "hunter",
        "objective": 0
    }))
    .unwrap();
    let _char_req: CharacterRequest =
        serde_json::from_value(serde_json::json!({ "character": "Ana" })).unwrap();

    // Nenhum .ts gerado pode conter "bigint" (u64/i64 no fio).
    let tmp = tempfile::tempdir().unwrap();
    export_into(tmp.path());
    for (name, body) in ts_files(tmp.path()) {
        assert!(
            !String::from_utf8(body).unwrap().contains("bigint"),
            "{name}"
        );
    }
}

#[test]
fn ui_expects_the_same_protocol_version() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ui/src/connection/version.ts");
    let body = fs::read_to_string(&path).expect("ler ui/src/connection/version.ts");
    let expected = format!("PROTOCOL_VERSION = {PROTOCOL_VERSION};");
    assert!(body.contains(&expected), "version.ts deve conter `{expected}`");
}
