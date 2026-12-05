//! Coletor dos testes: um subscriber global só de captura, em memória e por thread (o runtime de
//! `#[tokio::test]` é current-thread). Um subscriber por teste falharia de forma intermitente por
//! causa do cache de interesse dos callsites. Nada vai para disco.

use std::cell::RefCell;
use std::sync::Once;

use tracing::Subscriber;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::{LookupSpan, Registry};

use super::{CharacterLayer, Record, is_own, record_of};

thread_local! {
    static CAPTURED: RefCell<Vec<Record>> = const { RefCell::new(Vec::new()) };
}

struct CaptureLayer;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for CaptureLayer {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        if is_own(event.metadata().target()) {
            let record = record_of(event, &ctx);
            CAPTURED.with(|c| c.borrow_mut().push(record));
        }
    }
}

/// Instala o subscriber de captura (1x), sem limpar nada.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = tracing::subscriber::set_global_default(Registry::default().with(CharacterLayer).with(CaptureLayer));
    });
}

/// Instala e esvazia o buffer desta thread: chamar no começo do teste que verifica logs.
pub fn start() {
    install();
    CAPTURED.with(|c| c.borrow_mut().clear());
}

pub fn take() -> Vec<Record> {
    CAPTURED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// As mensagens desde a última leitura como sairiam no texto (sem horário): `WARN [Nome] msg`.
/// Os registros de ação ficam de fora, como no arquivo.
pub fn lines() -> Vec<String> {
    take().iter().filter(|r| r.target != super::ACTION_TARGET).map(Record::line).collect()
}
