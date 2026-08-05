// PlanState é uma PROJEÇÃO enxuta do mundo — só o que as ações desta fatia
// tocam. Deriva Copy: cada apply() produz um NOVO estado (o A* explora um grafo
// de estados, não muta um lugar). Copy exige que todo campo seja Copy, por isso
// pos é uma tupla e não algo com String/Vec.
//
// Ord/PartialOrd derivados existem só para o desempate estável do Ord do Node do
// A* (ver planner.rs) — não têm significado semântico de "estado maior/menor".
//
// PERF: sendo Copy + campos primitivos, o Hash/Eq do HashSet de "visitados" no A*
// compara/hasheia ~12 bytes inline, sem seguir ponteiro nem alocar. Em C# seria
// um `readonly struct` com Equals/GetHashCode automáticos; em Python um
// @dataclass(frozen=True); em JS não há equivalente barato (objetos são sempre
// por referência — daí a dor de dedup em A* em JS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlanState {
    pub pos: (i32, i32), // onde o personagem está no grid
    pub gathered: u32,   // quantas unidades de R já coletamos
    pub intermediate: u32, // unidades do material encadeado já craftadas (plan_craft)
    pub crafted: u32,      // unidades do alvo final já craftadas (plan_craft)
    pub defeated: u32,   // quantos monstros do alvo já derrotamos no plano
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn plan_state_e_copy_e_igualdade_por_valor() {
        let a = PlanState { pos: (2, 0), gathered: 3, intermediate: 0, crafted: 0, defeated: 0 };
        let b = a; // Copy: `a` continua válido após esta linha
        assert_eq!(a, b);
        assert_eq!(a.pos, (2, 0));
        assert_eq!(a.gathered, 3);
    }

    #[test]
    fn plan_state_serve_de_chave_em_hashset() {
        // O A* dedup estados num HashSet/HashMap; isto prova Hash+Eq coerentes.
        let mut vistos = HashSet::new();
        assert!(vistos.insert(PlanState { pos: (0, 0), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 }));
        assert!(!vistos.insert(PlanState { pos: (0, 0), gathered: 0, intermediate: 0, crafted: 0, defeated: 0 })); // duplicata não entra
        assert!(vistos.insert(PlanState { pos: (0, 0), gathered: 1, intermediate: 0, crafted: 0, defeated: 0 })); // gathered diferente = estado diferente
    }
}
