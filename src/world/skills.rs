// Modelo de XP e níveis de skill (funções puras, sem rede).
//
// Fonte dos dados: 69 respostas reais de POST .../action/gathering e .../action/crafting
// capturadas em logs/api-capture.jsonl (personagem com wisdom 0), copiadas para
// tests/fixtures/skill_xp_samples.jsonl. Níveis de recurso/item vêm do catálogo público.
// O nível de skill de cada amostra é o de ANTES da ação (se `<skill>_xp` pós-ação < xp
// ganho, a ação subiu de nível → nível anterior = atual − 1).
//
// Tudo marcado `v1` é aproximação que os dados NÃO fixam; a Task 6 calibra formalmente.
// Wisdom (bônus de XP) é ignorado: todas as amostras têm wisdom 0, então não há como
// medir o efeito — o modelo devolve o XP de wisdom 0.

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

// v1: nenhuma penalidade observada até diff 2 (ash_tree nível 1 com woodcutting 3 deu
// exatamente o previsto pela fórmula sem penalidade; ash_plank idem). A doc do jogo diz
// que há penalidade "quando o jogador está muito acima", sem número. Hipótese v1: até 10
// níveis acima = 1.0; daí decai linearmente até 0 em 20 níveis acima. Não verificado.
const PENALTY_FREE_DIFF: i32 = 10;
const PENALTY_ZERO_DIFF: i32 = 20;

fn level_penalty(target_level: i32, skill_level: i32) -> f64 {
    let diff = skill_level - target_level;
    if diff <= PENALTY_FREE_DIFF { return 1.0; }
    let span = (PENALTY_ZERO_DIFF - PENALTY_FREE_DIFF) as f64;
    (1.0 - (diff - PENALTY_FREE_DIFF) as f64 / span).max(0.0)
}

// ---- Coleta ----

// Fórmula documentada: round((base + resource_level/skill_level × 8) × penalidade × wisdom).
// Ajuste aos dados (63 coletas, todas em recursos nível 1):
//   woodcutting 1 → 13 (8×), 2 → 9 (27×), 3 → 8 (26×); fishing 1 → 13 (1×).
//   base = 5 reproduz as 63 EXATAMENTE: 5+8=13, 5+4=9, round(5+2.67)=8. Resíduo 0.
//   O divisor é o nível da SKILL, não o do personagem: com o nível do personagem (4–5)
//   ash_tree em woodcutting 1 daria round(5+8/5)=7, não 13.
// v1: base por nível de recurso. Só base(1)=5 é medido; a doc dá a faixa 5–36, então
//   interpolamos linearmente de 5 (nível 1) a 36 (nível 50).
fn gather_base(resource_level: i32) -> f64 {
    5.0 + 31.0 * (resource_level - 1).max(0) as f64 / 49.0
}

// XP de UMA coleta (inteiro, como o jogo devolve). skill_level <= 0 é tratado como 1.
// PERF: aritmética escalar O(1), zero alocação.
pub fn gather_xp(resource_level: i32, skill_level: i32) -> f64 {
    let sl = skill_level.max(1) as f64;
    let raw = gather_base(resource_level) + resource_level as f64 / sl * 8.0;
    (raw * level_penalty(resource_level, skill_level)).round()
}

// ---- Craft ----

// v1: XP de craft por unidade, multiplicador 1.0 (weapon/gear/jewelry).
// Ajuste: apprentice_gloves (weaponcrafting, 2×) e wooden_shield (gearcrafting, 1×), ambos
//   item nível 1 com skill 1 → 61. Resíduo 0.
// SEM termo nível_item/nível_skill: ash_plank deu 6/unidade tanto com woodcutting 2 quanto 3;
//   um termo à la coleta faria esses valores diferirem (só caberia numa janela de largura
//   ~0.07 do fator, ajuste frágil). Modelo mais simples consistente: plano até a penalidade.
// v1: crescimento com o nível do item. Só nível 1 (61) é medido; a doc dá base 50–1000,
//   então interpolamos linearmente de 61 (nível 1) a 1000 (nível 50).
fn craft_base(item_level: i32) -> f64 {
    61.0 + (1000.0 - 61.0) * (item_level - 1).max(0) as f64 / 49.0
}

fn craft_raw(item_level: i32, skill_level: i32) -> f64 {
    craft_base(item_level) * level_penalty(item_level, skill_level)
}

// XP de craft de UMA unidade numa skill de multiplicador 1.0 (inteiro).
pub fn craft_xp(item_level: i32, skill_level: i32) -> f64 {
    craft_raw(item_level, skill_level).round()
}

// Multiplicador de XP de craft por skill (relativo a weapon/gear = 1.0).
// - cooking: 38/61 — cooked_gudgeon (nível 1, cooking 1) → 38 (1 amostra, ajuste exato).
// - woodcutting: 6/61 — ash_plank (nível 1) → 18 (×3, wc 2), 12 (×2, wc 3), 6 (×1, wc 3);
//   6 por unidade nas três (ajuste exato, XP é por unidade produzida).
// - mining: v1 = 6/61, igual a woodcutting (ambos refino de matéria-prima; a doc diz que
//   mining tem XP reduzido). Não medido.
// - alchemy, jewelrycrafting: v1 = 1.0 (não medidos; a doc só cita mining e cooking como reduzidos).
pub fn craft_skill_factor(skill: &str) -> f64 {
    match skill {
        "cooking" => 38.0 / 61.0,
        "woodcutting" | "mining" => 6.0 / 61.0,
        _ => 1.0,
    }
}

// XP de craft de UMA unidade de um item da skill dada (inteiro). Multiplicar pela
// quantidade produzida pela receita dá o XP da ação.
pub fn craft_xp_for_skill(skill: &str, item_level: i32, skill_level: i32) -> f64 {
    (craft_raw(item_level, skill_level) * craft_skill_factor(skill)).round()
}

// ---- Curva de níveis ----

// XP necessário para sair do nível `level` (o `max_xp` que a API mostra nesse nível).
// Observado: nível 1 → 150 (todas as skills), 2 → 250 (weapon/woodcutting), 3 → 350
// (woodcutting). v1: linear, 50 + 100×nível — exato nos três pontos observados, mas a
// curva real além do 3 é desconhecida (jogos costumam acelerar; isto pode subestimar).
pub fn max_xp_at(level: i32) -> i32 {
    50 + 100 * level.max(1)
}

// Ações necessárias para ir de `from_level` (com `xp_now` de `max_xp_now`) a `to_level`,
// ganhando `xp_per_action` constante. = (resto do nível atual + Σ max_xp_at dos níveis
// intermediários) / xp_por_ação. Já no alvo → 0; xp_per_action <= 0 → infinito.
// Simplificação: XP/ação constante — na prática a coleta rende menos conforme a skill sobe.
// PERF: laço O(to−from) ≤ 50 iterações, escalar; cold path.
pub fn actions_to_level(xp_now: i32, max_xp_now: i32, from_level: i32, to_level: i32, xp_per_action: f64) -> f64 {
    if to_level <= from_level { return 0.0; }
    if xp_per_action <= 0.0 { return f64::INFINITY; }
    let rest = (max_xp_now - xp_now).max(0) as i64;
    let mid: i64 = ((from_level + 1)..to_level).map(|l| max_xp_at(l) as i64).sum();
    (rest + mid) as f64 / xp_per_action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_xp_decreases_when_skill_far_above_resource() {
        // Dado real: ash_tree (nível 1) deu 13/9/8 com woodcutting 1/2/3.
        assert_eq!(gather_xp(1, 1), 13.0);
        assert_eq!(gather_xp(1, 2), 9.0);
        assert_eq!(gather_xp(1, 3), 8.0);
        assert!(gather_xp(1, 15) < gather_xp(1, 3));
        // v1: além de 10 níveis de diferença o XP decai até zerar.
        assert!(gather_xp(10, 25) < gather_xp(10, 20));
        assert_eq!(gather_xp(1, 30), 0.0);
    }

    #[test]
    fn gather_xp_increases_with_resource_level() {
        assert!(gather_xp(5, 10) > gather_xp(1, 10));
        assert!(gather_xp(20, 20) > gather_xp(10, 20));
    }

    #[test]
    fn craft_xp_matches_captured_samples() {
        // Respostas reais: apprentice_gloves (weaponcrafting) e wooden_shield (gearcrafting),
        // item nível 1, skill 1 → 61; cooked_gudgeon (cooking 1) → 38; ash_plank
        // (woodcutting 2 e 3) → 6 por unidade. Tolerância 0: o modelo devolve XP inteiro
        // (round) e os fatores foram ajustados a estas amostras (in-sample, ver doc).
        assert_eq!(craft_xp(1, 1), 61.0);
        assert_eq!(craft_xp_for_skill("weaponcrafting", 1, 1), 61.0);
        assert_eq!(craft_xp_for_skill("gearcrafting", 1, 1), 61.0);
        assert_eq!(craft_xp_for_skill("cooking", 1, 1), 38.0);
        assert_eq!(craft_xp_for_skill("woodcutting", 1, 2), 6.0);
        assert_eq!(craft_xp_for_skill("woodcutting", 1, 3), 6.0);
        assert!(craft_xp(10, 10) > craft_xp(1, 10));
    }

    // Modelo inteiro contra o fixture de 69 respostas reais (logs/api-capture.jsonl).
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
                _ => craft_xp_for_skill(skill, tl, sl),
            };
            assert!((per_unit * q - real).abs() <= 1.0 * q, "amostra {line}: modelo {}", per_unit * q);
            n += 1;
        }
        assert_eq!(n, 69);
    }

    #[test]
    fn actions_to_level_zero_when_already_there() {
        assert_eq!(actions_to_level(10, 150, 3, 3, 13.0), 0.0);
        assert_eq!(actions_to_level(10, 150, 5, 3, 13.0), 0.0);
    }

    #[test]
    fn actions_to_level_scales_with_xp_per_action() {
        // Nível 1 com 50/150 → faltam 100 p/ o 2; do 2 ao 3 mais 250 (curva v1, real).
        assert_eq!(actions_to_level(50, 150, 1, 2, 10.0), 10.0);
        assert_eq!(actions_to_level(50, 150, 1, 3, 10.0), 35.0);
        assert_eq!(actions_to_level(50, 150, 1, 3, 20.0), 17.5);
        assert!(actions_to_level(50, 150, 1, 3, 0.0).is_infinite());
    }

    #[test]
    fn max_xp_curve_matches_observed_levels() {
        // Observado nas capturas: nível 1 → 150, 2 → 250, 3 → 350.
        assert_eq!((max_xp_at(1), max_xp_at(2), max_xp_at(3)), (150, 250, 350));
    }

    #[test]
    fn skill_xp_lookup_by_name() {
        let mut x = SkillXp::default();
        x.xp[4] = 7; x.max_xp[4] = 150; // índice 4 = alchemy em Skills::KNOWN
        assert_eq!(x.of("alchemy"), (7, 150));
        assert_eq!(x.of("bogus"), (0, 0));
    }
}
