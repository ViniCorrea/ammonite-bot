use crate::models::TaskKind;

// Perfil de personagem = a "especialidade" que o coordenador (L3b) atribuirá no futuro.
// Hoje só diz quais tipos de task este personagem aceita, em ORDEM DE PREFERÊNCIA.
// Seam da opção C (escolha por custo/benefício): a lista vira peso/desempate, não regra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterProfile {
    task_kinds: Vec<TaskKind>,
}

impl Default for CharacterProfile {
    // Padrão = comportamento atual do bot (lutador): só tasks de monstros.
    fn default() -> Self { CharacterProfile { task_kinds: vec![TaskKind::Monsters] } }
}

impl CharacterProfile {
    pub fn new(task_kinds: Vec<TaskKind>) -> Self { CharacterProfile { task_kinds } }

    // "monsters" | "items,monsters" ... Vazio ou item inválido → Err com mensagem pronta p/ log.
    pub fn from_csv(csv: &str) -> Result<Self, String> {
        let kinds = csv.split(',').map(|p| p.parse::<TaskKind>()).collect::<Result<Vec<_>, _>>()?;
        Ok(CharacterProfile { task_kinds: kinds })
    }

    pub fn task_kinds(&self) -> &[TaskKind] { &self.task_kinds }
    pub fn accepts(&self, kind: TaskKind) -> bool { self.task_kinds.contains(&kind) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_monsters_only() {
        assert_eq!(CharacterProfile::default().task_kinds(), &[TaskKind::Monsters]);
    }

    #[test]
    fn csv_keeps_order() {
        let p = CharacterProfile::from_csv("items, monsters").unwrap();
        assert_eq!(p.task_kinds(), &[TaskKind::Items, TaskKind::Monsters]);
        assert!(p.accepts(TaskKind::Items));
    }

    #[test]
    fn csv_rejects_invalid_and_empty() {
        assert!(CharacterProfile::from_csv("monsters,bogus").is_err());
        assert!(CharacterProfile::from_csv("").is_err());
    }
}
