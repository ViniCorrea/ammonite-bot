// Modelo de XP e níveis de skill (funções puras, sem rede).
//
// Regras: doc oficial (docs.artifactsmmo.com/concepts/skills, lida em 2026-11-17), conferidas
// contra 137 respostas reais de POST .../action/gathering e .../action/crafting capturadas em
// logs/api-capture.jsonl e copiadas para tests/fixtures/skill_xp_samples.jsonl (resíduo 0).
// O nível de skill de cada amostra é o de ANTES da ação (se `<skill>_xp` pós-ação < xp
// ganho, a ação subiu de nível → nível anterior = atual − 1).
//
// Wisdom (bônus de XP, ×(1 + wisdom×0.001)) é ignorado: todas as amostras têm wisdom 0 e o
// personagem não tem gear com wisdom — o modelo devolve o XP de wisdom 0 (subestima ≤ 0.1%/ponto).

use crate::models::Skills;

// XP atual e XP do próximo nível por skill, indexados como `Skills::KNOWN`.
// PERF: dois arrays de 8 i32 inline (64 bytes), Copy, zero heap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkillXp {
    pub xp: [i32; 8],
    pub max_xp: [i32; 8],
}

impl SkillXp {
    // (xp, max_xp) da skill pelo nome; skill desconhecida → (0, 0).
    // PERF: busca linear em 8 &str — O(8) comparações; irrelevante (cold path).
    pub fn of(&self, skill: &str) -> (i32, i32) {
        Skills::KNOWN.iter().position(|k| *k == skill)
            .map_or((0, 0), |i| (self.xp[i], self.max_xp[i]))
    }
}

// ---- Penalidade por diferença de nível (coleta e craft) ----

// Doc: até 10 níveis acima do recurso/item → 1.0; MAIS de 10 acima → 0 (degrau, não rampa).
// Confirmado ao vivo só até diff 2 (copper/ash nível 1 com skill 3); o degrau é da doc.
const PENALTY_FREE_DIFF: i32 = 10;

fn level_penalty(target_level: i32, skill_level: i32) -> f64 {
    if skill_level - target_level > PENALTY_FREE_DIFF { 0.0 } else { 1.0 }
}

// ---- Coleta ----

// Doc: round((base + nível_recurso/nível_skill × 8) × penalidade × wisdom).
// O divisor é o nível da SKILL (não o do personagem) — confirmado: copper_rocks/ash_tree nível 1
// deram 13/9/8 com a skill em 1/2/3 (5+8, 5+4, round(5+2.67)).
// Base por faixa de nível do recurso (tabela da doc). Só a faixa <10 (5) é medida ao vivo.
fn gather_base(resource_level: i32) -> f64 {
    match resource_level {
        ..=9 => 5.0,
        10..=19 => 10.0,
        20..=29 => 13.0,
        30..=34 => 16.0,
        35..=39 => 20.0,
        40..=44 => 28.0,
        _ => 36.0,
    }
}

// XP de UMA coleta (inteiro, como o jogo devolve). skill_level <= 0 é tratado como 1.
// PERF: aritmética escalar O(1), zero alocação.
pub fn gather_xp(resource_level: i32, skill_level: i32) -> f64 {
    let sl = skill_level.max(1) as f64;
    let raw = gather_base(resource_level) + resource_level as f64 / sl * 8.0;
    (raw * level_penalty(resource_level, skill_level)).round()
}

// ---- Craft ----

// (base, coeficiente) por faixa de nível do ITEM (tabela da doc). Só a faixa <5 (50, 25) é
// medida ao vivo (todas as receitas ao alcance são nível 1).
fn craft_table(item_level: i32) -> (f64, f64) {
    match item_level {
        ..=4 => (50.0, 25.0),
        5..=9 => (100.0, 30.0),
        10..=14 => (200.0, 35.0),
        15..=19 => (325.0, 40.0),
        20..=24 => (450.0, 45.0),
        25..=29 => (550.0, 50.0),
        30..=34 => (650.0, 55.0),
        35..=39 => (750.0, 60.0),
        40..=44 => (850.0, 65.0),
        _ => (1000.0, 70.0),
    }
}

// Multiplicador de craft. Doc: refino de mining/woodcutting (barras, tábuas) usa 0.1 fixo; as
// demais skills usam clamp(0.2832 + 0.2171·√max(1, n), 0.50, 1.55), n = TOTAL de unidades de
// insumo consumidas por 1 craft (não o nº de tipos). Confirmado: 6 penas → 0.815 (61 XP),
// 1 gudgeon → 0.5003 (38 XP), 10 minérios/madeiras → 0.1 (8/6 XP).
pub fn craft_multiplier(skill: &str, ingredient_count: i32) -> f64 {
    match skill {
        "mining" | "woodcutting" => 0.1,
        _ => (0.2832 + 0.2171 * (ingredient_count.max(1) as f64).sqrt()).clamp(0.50, 1.55),
    }
}

// XP de UM craft (inteiro) de um item da skill dada, com `ingredient_count` unidades de insumo
// por craft. Doc: round((base + nível_item/nível_skill × coef) × mult × penalidade × wisdom).
// O XP é por CRAFT, arredondado e somado no lote; a quantidade produzida pela receita NÃO
// multiplica o XP. Ex. real: apprentice_gloves → 61 (weaponcrafting 1), 51 (weaponcrafting 2).
// PERF: aritmética escalar O(1), zero alocação.
pub fn craft_xp_for_skill(skill: &str, item_level: i32, skill_level: i32, ingredient_count: i32) -> f64 {
    let (base, coef) = craft_table(item_level);
    let raw = base + item_level as f64 / skill_level.max(1) as f64 * coef;
    (raw * craft_multiplier(skill, ingredient_count) * level_penalty(item_level, skill_level)).round()
}

// ---- Curva de níveis ----

// XP para sair do nível `level` (o `max_xp` da API nesse nível): tabela oficial, igual para
// skills e combate. Confirmado ao vivo: 1 → 150, 2 → 250, 3 → 350 (skills), 5 → 700 (personagem).
// Nível 50 é o máximo → 0. Nível < 1 → tratado como 1.
const MAX_XP: [i32; 49] = [
    150, 250, 350, 450, 700, 950, 1200, 1450, 1700, 2100,
    2500, 2900, 3300, 3700, 4400, 5100, 5800, 6500, 7200, 8200,
    9200, 10200, 11200, 12200, 13400, 14600, 15800, 17000, 18200, 19700,
    21200, 22700, 24200, 25700, 27500, 29300, 31100, 32900, 34700, 36500,
    38600, 40700, 42800, 44900, 47000, 48800, 50600, 52400, 54200,
];

pub fn max_xp_at(level: i32) -> i32 {
    MAX_XP.get((level.max(1) - 1) as usize).copied().unwrap_or(0)
}

// Ações necessárias para ir de `from_level` (com `xp_now` de `max_xp_now`) a `to_level`, com o
// XP por ação de CADA nível dado por `xp_at_level(l)`: Σ_l (XP que falta no nível l) / xp_at(l).
// O XP por coleta/craft CAI conforme a skill sobe (o divisor da fórmula é o nível da skill;
// copper_rocks: 13/9/8/7 com mining 1/2/3/4), então assumir o XP do nível atual para o caminho
// todo subestimava o custo (mining 1→5: ≈92 em vez de ≈147 coletas) e a meta estourava o teto
// de esforço no MEIO do treino em vez de ser recusada no início.
// Já no alvo → 0; algum nível com XP a ganhar e xp_at <= 0 (ou NaN) → infinito.
// PERF: laço O(to−from) ≤ 50 iterações, 1 chamada da closure por nível (aritmética escalar);
// genérico (monomorfizado), sem alocação; cold path.
pub fn actions_to_level_with(xp_now: i32, max_xp_now: i32, from_level: i32, to_level: i32, xp_at_level: impl Fn(i32) -> f64) -> f64 {
    let mut total = 0.0;
    for l in from_level..to_level {
        let need = if l == from_level { (max_xp_now - xp_now).max(0) } else { max_xp_at(l) } as f64;
        if need <= 0.0 { continue; }
        let per = xp_at_level(l);
        if per.is_nan() || per <= 0.0 { return f64::INFINITY; }
        total += need / per;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_xp_decreases_when_skill_far_above_resource() {
        // Dado real: ash_tree e copper_rocks (nível 1) deram 13/9/8 com a skill em 1/2/3.
        assert_eq!(gather_xp(1, 1), 13.0);
        assert_eq!(gather_xp(1, 2), 9.0);
        assert_eq!(gather_xp(1, 3), 8.0);
        assert_eq!(gather_xp(1, 4), 7.0); // real: copper_rocks com mining 4
        assert!(gather_xp(1, 11) < gather_xp(1, 3));
        // Doc oficial: até 10 níveis acima → sem penalidade; mais de 10 → 0 XP (degrau).
        assert_eq!(gather_xp(1, 11), 6.0);
        assert_eq!(gather_xp(1, 12), 0.0);
        assert_eq!(gather_xp(10, 21), 0.0);
        assert_eq!(gather_xp(1, 30), 0.0);
    }

    #[test]
    fn gather_xp_increases_with_resource_level() {
        // Tabela de XP base da doc por nível de recurso: <10 → 5, 10–19 → 10, 45+ → 36.
        assert_eq!(gather_xp(10, 10), 18.0);
        assert_eq!(gather_xp(20, 20), 21.0);
        assert_eq!(gather_xp(45, 45), 44.0);
        assert!(gather_xp(5, 10) > gather_xp(1, 10));
        assert!(gather_xp(20, 20) > gather_xp(10, 20));
    }

    #[test]
    fn craft_xp_matches_captured_samples() {
        // Respostas reais (tolerância 0, XP inteiro): apprentice_gloves (6 penas) 61 com
        // weaponcrafting 1 e 51 com weaponcrafting 2; wooden_shield (6 tábuas) 61; cooked_gudgeon
        // (1 gudgeon) 38; copper_bar (10 minérios) 8 com mining 1 e 6 com mining 2; ash_plank
        // (10 madeiras) 6 com woodcutting 2 e 3.
        assert_eq!(craft_xp_for_skill("weaponcrafting", 1, 1, 6), 61.0);
        assert_eq!(craft_xp_for_skill("weaponcrafting", 1, 2, 6), 51.0);
        assert_eq!(craft_xp_for_skill("gearcrafting", 1, 1, 6), 61.0);
        assert_eq!(craft_xp_for_skill("cooking", 1, 1, 1), 38.0);
        assert_eq!(craft_xp_for_skill("mining", 1, 1, 10), 8.0);
        assert_eq!(craft_xp_for_skill("mining", 1, 2, 10), 6.0);
        assert_eq!(craft_xp_for_skill("woodcutting", 1, 2, 10), 6.0);
        assert_eq!(craft_xp_for_skill("woodcutting", 1, 3, 10), 6.0);
        assert_eq!(craft_xp_for_skill("mining", 1, 4, 10), 6.0); // real: copper_bar com mining 4
        // Cresce com o nível do item (tabela base/coeficiente da doc).
        assert!(craft_xp_for_skill("weaponcrafting", 10, 10, 6) > craft_xp_for_skill("weaponcrafting", 1, 10, 6));
        // Mais de 10 níveis acima do item → 0.
        assert!(craft_xp_for_skill("weaponcrafting", 1, 11, 6) > 0.0);
        assert_eq!(craft_xp_for_skill("weaponcrafting", 1, 12, 6), 0.0);
    }

    #[test]
    fn craft_multiplier_follows_ingredient_count_and_clamps() {
        // Refino (mining/woodcutting): fixo 0.1. Demais: 0.2832 + 0.2171·√max(1,n), em [0.5, 1.55].
        assert_eq!(craft_multiplier("mining", 10), 0.1);
        assert_eq!(craft_multiplier("woodcutting", 3), 0.1);
        assert!((craft_multiplier("weaponcrafting", 6) - (0.2832 + 0.2171 * 6f64.sqrt())).abs() < 1e-12);
        assert_eq!(craft_multiplier("cooking", 0), craft_multiplier("cooking", 1));
        assert_eq!(craft_multiplier("gearcrafting", 100), 1.55);
    }

    // Modelo inteiro contra o fixture de respostas reais (logs/api-capture.jsonl).
    // Tolerância fixada ANTES de rodar: |modelo×quantidade − real| ≤ 1 XP por unidade.
    #[test]
    fn model_matches_captured_fixture() {
        let fixture = include_str!("../../tests/fixtures/skill_xp_samples.jsonl");
        let mut n = 0;
        for line in fixture.lines().filter(|l| !l.trim().is_empty()) {
            let s: serde_json::Value = serde_json::from_str(line).unwrap();
            let skill = s["skill"].as_str().unwrap();
            let sl = s["skill_level"].as_i64().unwrap() as i32;
            let tl = s["target_level"].as_i64().unwrap() as i32;
            let q = s["quantity"].as_i64().unwrap() as f64;
            let real = s["xp"].as_f64().unwrap();
            let per_unit = match s["kind"].as_str().unwrap() {
                "gather" => gather_xp(tl, sl),
                _ => craft_xp_for_skill(skill, tl, sl, s["ingredients"].as_i64().unwrap() as i32),
            };
            assert!((per_unit * q - real).abs() <= 1.0 * q, "amostra {line}: modelo {}", per_unit * q);
            n += 1;
        }
        assert_eq!(n, 141);
    }

    #[test]
    fn actions_to_level_zero_when_already_there() {
        assert_eq!(actions_to_level_with(10, 150, 3, 3, |_| 13.0), 0.0);
        assert_eq!(actions_to_level_with(10, 150, 5, 3, |_| 13.0), 0.0);
    }

    #[test]
    fn actions_to_level_scales_with_xp_per_action() {
        // Nível 1 com 50/150 → faltam 100 p/ o 2; do 2 ao 3 mais 250 (tabela oficial).
        assert_eq!(actions_to_level_with(50, 150, 1, 2, |_| 10.0), 10.0);
        assert_eq!(actions_to_level_with(50, 150, 1, 3, |_| 10.0), 35.0);
        assert_eq!(actions_to_level_with(50, 150, 1, 3, |_| 20.0), 17.5);
        assert!(actions_to_level_with(50, 150, 1, 3, |_| 0.0).is_infinite());
        assert!(actions_to_level_with(50, 150, 1, 3, |_| f64::NAN).is_infinite());
    }

    #[test]
    fn actions_to_level_sums_xp_of_each_level() {
        // Mining 1→5 em copper_rocks (nível 1): XP por coleta 13/9/8/7 nos níveis 1–4 (fixture
        // tem os quatro reais; o 7 do mining 4 veio na verificação ao vivo final).
        assert_eq!([1, 2, 3, 4].map(|l| gather_xp(1, l)), [13.0, 9.0, 8.0, 7.0]);
        let n = actions_to_level_with(0, 150, 1, 5, |l| gather_xp(1, l));
        let want = 150.0 / 13.0 + 250.0 / 9.0 + 350.0 / 8.0 + 450.0 / 7.0;
        assert!((n - want).abs() < 1e-9 && (n - 147.35).abs() < 0.01, "{n}");
        // XP constante do nível 1 subestimaria: 1200 / 13 ≈ 92.3.
        assert!(n > 1200.0 / 13.0 + 50.0);
        // Nível no caminho sem XP (penalidade > 10 níveis) → infinito.
        assert!(actions_to_level_with(0, 150, 1, 4, |l| if l == 3 { 0.0 } else { 10.0 }).is_infinite());
    }

    #[test]
    fn max_xp_curve_matches_observed_levels() {
        // Observado nas capturas: nível 1 → 150, 2 → 250, 3 → 350 (skills) e 5 → 700
        // (personagem). Demais pontos: tabela oficial (vale para skills e combate).
        assert_eq!((max_xp_at(1), max_xp_at(2), max_xp_at(3)), (150, 250, 350));
        assert_eq!((max_xp_at(4), max_xp_at(5), max_xp_at(6)), (450, 700, 950));
        assert_eq!((max_xp_at(10), max_xp_at(30), max_xp_at(49)), (2100, 19700, 54200));
        // Nível 50 é o máximo: nada a ganhar.
        assert_eq!(max_xp_at(50), 0);
        assert_eq!(max_xp_at(0), 150);
    }

    #[test]
    fn skill_xp_lookup_by_name() {
        let mut x = SkillXp::default();
        x.xp[4] = 7; x.max_xp[4] = 150; // índice 4 = alchemy em Skills::KNOWN
        assert_eq!(x.of("alchemy"), (7, 150));
        assert_eq!(x.of("bogus"), (0, 0));
    }
}
