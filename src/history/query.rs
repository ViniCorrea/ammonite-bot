// Leitura do histórico para `GET /api/history`: conexão própria, só de leitura, com as somas
// feitas pelo SQL. Síncrona (quem chama usa `spawn_blocking`).

use std::path::Path;
use std::time::Duration;

use protocol::{DropRow, ErrorPoint, HistoryEvent, LevelPoint, XpPoint};
use rusqlite::{named_params, Connection, OpenFlags};

use crate::history::store::StoreError;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Day,
    Week,
    /// Tudo o que há no arquivo (um por season).
    Season,
}

impl Range {
    pub fn parse(s: &str) -> Option<Range> {
        match s {
            "24h" => Some(Range::Day),
            "7d" => Some(Range::Week),
            "season" => Some(Range::Season),
            _ => None,
        }
    }
}

pub struct Params {
    pub range: Range,
    /// `None` = todos.
    pub character: Option<String>,
    /// Minutos a leste de UTC.
    pub tz_minutes: i32,
    pub now_ms: i64,
}

/// As séries de `HistoryView`, sem os detalhes da gravação.
pub struct Series {
    pub from: f64,
    pub to: f64,
    pub bucket_ms: f64,
    pub tz_offset_ms: f64,
    pub xp: Vec<XpPoint>,
    pub errors: Vec<ErrorPoint>,
    pub levels: Vec<LevelPoint>,
    pub events: Vec<HistoryEvent>,
    pub drops: Vec<DropRow>,
}

impl Series {
    /// Sem nada para ler (banco que não abriu).
    pub fn empty(params: &Params) -> Series {
        Series {
            from: params.now_ms as f64,
            to: params.now_ms as f64,
            bucket_ms: HOUR_MS as f64,
            tz_offset_ms: f64::from(params.tz_minutes) * 60_000.0,
            xp: vec![],
            errors: vec![],
            levels: vec![],
            events: vec![],
            drops: vec![],
        }
    }
}

// PERF: abre uma conexão por pedido (a aba pede a cada 60 s) e na season varre o arquivo inteiro;
// se ficar lento, uma tabela de resumo por hora, escrita junto com `action`, resolve.
pub fn read(path: &Path, params: &Params) -> Result<Series, StoreError> {
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    // Uma transação só: todas as séries saem do mesmo instante do banco.
    let tx = conn.transaction()?;
    let tz = i64::from(params.tz_minutes) * 60_000;
    // O começo recua até a virada da hora local, para o primeiro intervalo vir inteiro.
    let hour_start = |at: i64| (at + tz) / HOUR_MS * HOUR_MS - tz;
    let (from, bucket) = match params.range {
        Range::Day => (hour_start(params.now_ms - DAY_MS), HOUR_MS),
        Range::Week => (hour_start(params.now_ms - 7 * DAY_MS), HOUR_MS),
        Range::Season => {
            let first: Option<i64> = tx.query_row(
                "SELECT MIN(t) FROM (SELECT MIN(at_ms) AS t FROM action UNION ALL
                 SELECT MIN(at_ms) FROM level UNION ALL SELECT MIN(at_ms) FROM event)",
                [], |r| r.get(0))?;
            (first.unwrap_or(params.now_ms), DAY_MS)
        }
    };
    let who = params.character.as_deref();

    // Início do intervalo no fuso pedido (divisão inteira: `at_ms` é positivo).
    let xp = tx
        .prepare(
            "SELECT (at_ms + :tz) / :b * :b - :tz AS t, character, SUM(xp) FROM action
             WHERE at_ms >= :from AND xp IS NOT NULL AND (:who IS NULL OR character = :who)
             GROUP BY t, character ORDER BY t, character")?
        .query_map(named_params! {":tz": tz, ":b": bucket, ":from": from, ":who": who}, |r| {
            Ok(XpPoint { t: r.get::<_, i64>(0)? as f64, character: r.get(1)?, xp: r.get::<_, i64>(2)? as f64 })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let errors = tx
        .prepare(
            "SELECT (at_ms + :tz) / :b * :b - :tz AS t, error_code, COUNT(*) FROM action
             WHERE at_ms >= :from AND ok = 0 AND (:who IS NULL OR character = :who)
             GROUP BY t, error_code ORDER BY t, error_code")?
        .query_map(named_params! {":tz": tz, ":b": bucket, ":from": from, ":who": who}, |r| {
            Ok(ErrorPoint { t: r.get::<_, i64>(0)? as f64, code: r.get(1)?, count: r.get(2)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    // O nível que já valia no começo do período (último gravado antes dele), depois as mudanças.
    let levels = tx
        .prepare(
            "SELECT :from AS t, character, skill, level, rowid AS seq FROM level WHERE rowid IN
                 (SELECT MAX(rowid) FROM level WHERE at_ms < :from AND (:who IS NULL OR character = :who)
                  GROUP BY character, skill)
             UNION ALL
             SELECT at_ms, character, skill, level, rowid FROM level
                 WHERE at_ms >= :from AND (:who IS NULL OR character = :who)
             ORDER BY t, seq")?
        .query_map(named_params! {":from": from, ":who": who}, |r| {
            Ok(LevelPoint { t: r.get::<_, i64>(0)? as f64, character: r.get(1)?, skill: r.get(2)?, level: r.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let events = tx
        .prepare(
            "SELECT at_ms, character, kind, detail FROM event
             WHERE at_ms >= :from AND (:who IS NULL OR character = :who) ORDER BY at_ms, rowid")?
        .query_map(named_params! {":from": from, ":who": who}, |r| {
            Ok(HistoryEvent { t: r.get::<_, i64>(0)? as f64, character: r.get(1)?, kind: r.get(2)?, detail: r.get(3)? })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    // Denominador: toda ação bem-sucedida naquela origem, com ou sem drop.
    let drops = tx
        .prepare(
            "WITH acts AS (SELECT id, kind, target FROM action
                 WHERE ok = 1 AND kind IN ('fight', 'gather') AND at_ms >= :from AND (:who IS NULL OR character = :who)),
             totals AS (SELECT kind, target, COUNT(*) AS n FROM acts GROUP BY kind, target)
             SELECT i.code, a.kind, a.target, SUM(i.quantity) AS q, t.n FROM acts a
             JOIN item i ON i.action_id = a.id
             JOIN totals t ON t.kind = a.kind AND t.target IS a.target
             GROUP BY i.code, a.kind, a.target ORDER BY q DESC, i.code, a.target")?
        .query_map(named_params! {":from": from, ":who": who}, |r| {
            Ok(DropRow { code: r.get(0)?, kind: r.get(1)?, source: r.get(2)?,
                quantity: r.get::<_, i64>(3)? as f64, actions: r.get::<_, i64>(4)? as f64 })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Series {
        from: from as f64,
        to: params.now_ms as f64,
        bucket_ms: bucket as f64,
        tz_offset_ms: tz as f64,
        xp,
        errors,
        levels,
        events,
        drops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::store::Store;
    use crate::history::{ActionRecord, EventKind, Levels, Record};
    use crate::models::{ItemStack, Skills};
    use rusqlite::Connection;
    use std::path::PathBuf;

    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;
    // Múltiplo exato de um dia: as bordas de hora e de dia UTC ficam óbvias.
    const NOW: i64 = 20_000 * DAY;

    fn db(records: &[Record]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        Store::open(&path, Duration::from_secs(1)).unwrap().write(records).unwrap();
        (dir, path)
    }

    struct A(ActionRecord);

    impl A {
        fn new(at_ms: i64, character: &str, kind: &'static str) -> A {
            A(ActionRecord { at_ms, character: character.into(), kind, target: None, ok: true, error_code: None,
                xp: None, gold: None, duration_ms: 1, items: vec![] })
        }
        fn xp(mut self, xp: i32) -> A { self.0.xp = Some(xp); self }
        fn on(mut self, target: &str) -> A { self.0.target = Some(target.into()); self }
        fn item(mut self, code: &str, quantity: i32) -> A { self.0.items.push(ItemStack { code: code.into(), quantity }); self }
        fn fail(mut self, code: Option<u32>) -> A { self.0.ok = false; self.0.error_code = code; self }
        fn rec(self) -> Record { Record::Action(self.0) }
    }

    fn levels(at_ms: i64, character: &str, level: i32) -> Record {
        let skills = Skills { mining: 1, woodcutting: 1, fishing: 1, cooking: 1, alchemy: 1, weaponcrafting: 1, gearcrafting: 1, jewelrycrafting: 1 };
        Record::Levels { at_ms, character: character.into(), levels: Levels { character: level, skills } }
    }

    fn event(at_ms: i64, character: &str) -> Record {
        Record::Event { at_ms, character: character.into(), kind: EventKind::Restart, detail: "boom".into() }
    }

    fn ask(path: &Path, range: Range, character: Option<&str>, tz_minutes: i32) -> Series {
        read(path, &Params { range, character: character.map(str::to_string), tz_minutes, now_ms: NOW }).unwrap()
    }

    fn total_xp(s: &Series) -> f64 {
        s.xp.iter().map(|p| p.xp).sum()
    }

    #[test]
    fn nomes_dos_periodos() {
        assert_eq!(["24h", "7d", "season", "1y"].map(Range::parse),
            [Some(Range::Day), Some(Range::Week), Some(Range::Season), None]);
    }

    #[test]
    fn periodo_corta_pelo_agora() {
        let (_d, p) = db(&[
            A::new(NOW - HOUR, "A", "gather").xp(1).rec(),
            A::new(NOW - 3 * DAY, "A", "gather").xp(10).rec(),
            A::new(NOW - 30 * DAY, "A", "gather").xp(100).rec(),
        ]);
        let day = ask(&p, Range::Day, None, 0);
        assert_eq!((total_xp(&day), day.from, day.to, day.bucket_ms), (1.0, (NOW - DAY) as f64, NOW as f64, HOUR as f64));
        assert_eq!(total_xp(&ask(&p, Range::Week, None, 0)), 11.0);
        let season = ask(&p, Range::Season, None, 0);
        assert_eq!((total_xp(&season), season.from, season.bucket_ms), (111.0, (NOW - 30 * DAY) as f64, DAY as f64));
    }

    // Às 14:37, a primeira hora do gráfico tem de ser a hora inteira: contada só a partir das
    // 14:37 de ontem, ela apareceria como uma queda que não houve.
    #[test]
    fn primeiro_intervalo_conta_a_hora_inteira() {
        let (_d, p) = db(&[
            A::new(NOW - DAY + 5, "A", "gather").xp(1).rec(),
            A::new(NOW - DAY - 1, "A", "gather").xp(10).rec(),
            A::new(NOW - 7 * DAY + 5, "A", "gather").xp(100).rec(),
        ]);
        let at = |range| read(&p, &Params { range, character: None, tz_minutes: -180, now_ms: NOW + 37 * 60_000 }).unwrap();
        let day = at(Range::Day);
        assert_eq!((day.from, total_xp(&day)), ((NOW - DAY) as f64, 1.0));
        let week = at(Range::Week);
        assert_eq!((week.from, total_xp(&week)), ((NOW - 7 * DAY) as f64, 111.0));
    }

    #[test]
    fn xp_soma_por_hora_e_personagem() {
        let (_d, p) = db(&[
            A::new(NOW - HOUR + 5, "A", "gather").xp(12).rec(),
            A::new(NOW - HOUR + 9, "A", "fight").xp(8).rec(),
            A::new(NOW - HOUR + 7, "B", "craft").xp(5).rec(),
            A::new(NOW - HOUR + 8, "A", "move").rec(),
        ]);
        let s = ask(&p, Range::Day, None, 0);
        let got: Vec<(f64, &str, f64)> = s.xp.iter().map(|x| (x.t, x.character.as_str(), x.xp)).collect();
        let hour = (NOW - HOUR) as f64;
        assert_eq!(got, [(hour, "A", 20.0), (hour, "B", 5.0)]);
    }

    #[test]
    fn season_agrupa_por_dia_local() {
        let (_d, p) = db(&[
            A::new(NOW + 2 * HOUR - DAY, "A", "gather").xp(1).rec(),
            A::new(NOW + 4 * HOUR - DAY, "A", "gather").xp(1).rec(),
        ]);
        let brt = ask(&p, Range::Season, None, -180);
        assert_eq!(brt.tz_offset_ms, -3.0 * HOUR as f64);
        // 02:00 UTC é 23:00 da véspera em BRT; o dia local começa às 03:00 UTC.
        assert_eq!(brt.xp.iter().map(|x| x.t).collect::<Vec<_>>(),
            [(NOW - 2 * DAY + 3 * HOUR) as f64, (NOW - DAY + 3 * HOUR) as f64]);
        assert_eq!(ask(&p, Range::Season, None, 0).xp.len(), 1);
    }

    #[test]
    fn erros_por_intervalo_e_codigo() {
        let (_d, p) = db(&[
            A::new(NOW - HOUR, "A", "gather").fail(Some(497)).rec(),
            A::new(NOW - HOUR + 1, "A", "gather").fail(Some(497)).rec(),
            A::new(NOW - HOUR + 2, "B", "fight").fail(None).rec(),
            A::new(NOW - HOUR + 3, "B", "fight").rec(),
        ]);
        let got: Vec<(Option<u32>, u32)> = ask(&p, Range::Day, None, 0).errors.iter().map(|e| (e.code, e.count)).collect();
        assert_eq!(got, [(None, 1), (Some(497), 2)]);
    }

    #[test]
    fn taxa_de_drop_conta_tambem_acoes_sem_drop() {
        let fight = |n: i64| A::new(NOW - HOUR + n, "A", "fight").on("chicken");
        let (_d, p) = db(&[
            fight(0).item("feather", 2).rec(), fight(1).rec(), fight(2).rec(), fight(3).rec(),
            fight(4).fail(Some(497)).rec(),
            A::new(NOW - HOUR, "A", "craft").on("cooked_chicken").item("cooked_chicken", 1).rec(),
        ]);
        let d = ask(&p, Range::Day, None, 0).drops;
        assert_eq!(d, vec![DropRow { code: "feather".into(), kind: "fight".into(), source: Some("chicken".into()), quantity: 2.0, actions: 4.0 }]);
    }

    #[test]
    fn filtro_por_personagem_vale_para_tudo() {
        let both = |who: &str| vec![
            A::new(NOW - HOUR, who, "fight").on("chicken").xp(3).item("feather", 1).rec(),
            A::new(NOW - HOUR, who, "fight").on("chicken").fail(Some(497)).rec(),
            levels(NOW - HOUR, who, 5),
            event(NOW - HOUR, who),
        ];
        let (_d, p) = db(&[both("A"), both("B")].concat());
        let s = ask(&p, Range::Day, Some("A"), 0);
        assert!(s.xp.iter().all(|x| x.character == "A") && total_xp(&s) == 3.0);
        assert_eq!(s.errors.iter().map(|e| e.count).sum::<u32>(), 1);
        assert!(!s.levels.is_empty() && s.levels.iter().all(|l| l.character == "A"));
        assert_eq!(s.events.iter().map(|e| (e.character.as_str(), e.kind.as_str(), e.detail.as_str())).collect::<Vec<_>>(), [("A", "restart", "boom")]);
        assert_eq!((s.drops[0].quantity, s.drops[0].actions), (1.0, 1.0));
    }

    #[test]
    fn nivel_anterior_ao_periodo_aparece_no_inicio() {
        let (_d, p) = db(&[levels(NOW - 20 * DAY, "A", 4), levels(NOW - 10 * DAY, "A", 5)]);
        let s = ask(&p, Range::Day, None, 0);
        let own: Vec<(f64, i32)> = s.levels.iter().filter(|l| l.skill.is_empty()).map(|l| (l.t, l.level)).collect();
        assert_eq!(own, [((NOW - DAY) as f64, 5)]);
        assert_eq!(s.levels.len(), 9);
    }

    #[test]
    fn banco_vazio_devolve_series_vazias() {
        let (_d, p) = db(&[]);
        let s = ask(&p, Range::Season, None, 0);
        assert_eq!((s.from, s.to), (NOW as f64, NOW as f64));
        assert!(s.xp.is_empty() && s.errors.is_empty() && s.levels.is_empty() && s.events.is_empty() && s.drops.is_empty());
    }

    #[test]
    fn le_enquanto_outro_grava() {
        let (_d, p) = db(&[A::new(NOW - HOUR, "A", "gather").xp(1).rec()]);
        let writer = Connection::open(&p).unwrap();
        writer.execute_batch(&format!(
            "BEGIN IMMEDIATE; INSERT INTO action (at_ms, character, kind, ok, xp, duration_ms) VALUES ({}, 'A', 'gather', 1, 50, 1)",
            NOW - HOUR)).unwrap();
        assert_eq!(total_xp(&ask(&p, Range::Day, None, 0)), 1.0);
        writer.execute_batch("COMMIT").unwrap();
        assert_eq!(total_xp(&ask(&p, Range::Day, None, 0)), 51.0);
    }

    #[test]
    fn nao_cria_nem_escreve() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history-s9.db");
        let params = Params { range: Range::Day, character: None, tz_minutes: 0, now_ms: NOW };
        assert!(read(&path, &params).is_err());
        assert!(!path.exists());
    }
}
