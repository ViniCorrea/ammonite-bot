// Histórico do que o bot fez, para gráficos e perguntas futuras (ADR-0035). Só escrita aqui:
// nada do que é gravado volta a influenciar uma decisão.

pub mod query;
pub mod store;
mod writer;

pub use writer::{Details, History, Options, Status};

use crate::models::{Character, ItemStack, Skills};

/// Nível do personagem e das skills num instante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Levels {
    pub character: i32,
    pub skills: Skills,
}

impl Levels {
    pub fn of(c: &Character) -> Levels {
        Levels { character: c.level, skills: c.skills() }
    }
}

/// Uma ação enviada ao servidor, com o resultado final.
// PERF: `character` e `target` são Strings alocadas por ação (~0,2/s com 5 personagens): um
// `Arc<str>` ou ids internados pouparia a cópia sem diferença perceptível.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionRecord {
    pub at_ms: i64,
    pub character: String,
    /// O id de `brain::step::action_name`.
    pub kind: &'static str,
    pub target: Option<String>,
    pub ok: bool,
    pub error_code: Option<u32>,
    pub xp: Option<i32>,
    pub gold: Option<i32>,
    pub duration_ms: u64,
    pub items: Vec<ItemStack>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Restart,
    BreakerTrip,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Restart => "restart",
            EventKind::BreakerTrip => "breaker_trip",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Action(ActionRecord),
    /// Níveis vistos agora; só o que mudou vira linha.
    Levels { at_ms: i64, character: String, levels: Levels },
    Event { at_ms: i64, character: String, kind: EventKind, detail: String },
}
