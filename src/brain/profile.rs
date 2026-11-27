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

    // Perfil por papel (slice 5). Por ora TODO papel devolve o padrão de hoje — o
    // comportamento por papel chega na Task 3; aqui é só o seam.
    pub fn for_role(_role: Role) -> Self { CharacterProfile::default() }

    pub fn task_kinds(&self) -> &[TaskKind] { &self.task_kinds }
    pub fn accepts(&self, kind: TaskKind) -> bool { self.task_kinds.contains(&kind) }
}

// Papel do personagem (slice 5, multi-personagem). Aqui só existe o PARSE — o que cada
// papel muda nas decisões é a Task 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role { Fighter, Miner, Woodcutter, Crafter, Generalist }

impl std::str::FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fighter" => Ok(Role::Fighter),
            "miner" => Ok(Role::Miner),
            "woodcutter" => Ok(Role::Woodcutter),
            "crafter" => Ok(Role::Crafter),
            "generalist" => Ok(Role::Generalist),
            other => Err(format!(
                "papel desconhecido '{other}' (válidos: fighter, miner, woodcutter, crafter, generalist)"
            )),
        }
    }
}

// Um personagem a rodar: nome (exato, como na API) + papel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterSpec { pub name: String, pub role: Role }

// Limite de personagens por conta no jogo.
pub const MAX_CHARACTERS: usize = 5;

// Nome válido de personagem na API: 3–12 de [A-Za-z0-9_-].
fn valid_name(n: &str) -> bool {
    (3..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// `ARTIFACTSMMO_CHARACTERS`: "Nome[:papel],Nome[:papel]..." (papel padrão: generalist).
// 1–5 entradas, sem nomes repetidos (comparação exata). Err = mensagem pronta para o log de boot.
pub fn parse_characters(csv: &str) -> Result<Vec<CharacterSpec>, String> {
    let mut out: Vec<CharacterSpec> = Vec::new();
    for raw in csv.split(',') {
        let entry = raw.trim();
        if entry.is_empty() {
            return Err(format!("entrada vazia na lista de personagens '{csv}'"));
        }
        let (name, role) = match entry.split_once(':') {
            Some((n, r)) => (n.trim(), r.parse::<Role>().map_err(|e| format!("personagem '{}': {e}", n.trim()))?),
            None => (entry, Role::Generalist),
        };
        if !valid_name(name) {
            return Err(format!("nome de personagem inválido '{name}' (3–12 caracteres de A-Z a-z 0-9 _ -)"));
        }
        // PERF: busca linear — no máximo 5 entradas, um HashSet seria só cerimônia.
        if out.iter().any(|s| s.name == name) {
            return Err(format!("personagem '{name}' repetido na lista"));
        }
        out.push(CharacterSpec { name: name.to_string(), role });
    }
    if out.len() > MAX_CHARACTERS {
        return Err(format!("{} personagens na lista; o máximo por conta é {MAX_CHARACTERS}", out.len()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, role: Role) -> CharacterSpec { CharacterSpec { name: name.to_string(), role } }

    #[test]
    fn parse_characters_accepts_roles_and_defaults() {
        let v = parse_characters("Vang:fighter, Vang_Miner:MINER,wood-1:Woodcutter,Crafty:crafter,Gen").unwrap();
        assert_eq!(v, vec![
            spec("Vang", Role::Fighter), spec("Vang_Miner", Role::Miner), spec("wood-1", Role::Woodcutter),
            spec("Crafty", Role::Crafter), spec("Gen", Role::Generalist),
        ]);
        assert_eq!(parse_characters("Solo").unwrap(), vec![spec("Solo", Role::Generalist)]);
        assert_eq!(parse_characters("Solo:generalist").unwrap(), vec![spec("Solo", Role::Generalist)]);
        // for_role: hoje é o padrão para todo papel.
        assert_eq!(CharacterProfile::for_role(Role::Miner), CharacterProfile::default());
    }

    #[test]
    fn parse_characters_rejects_duplicates_bad_names_and_more_than_5() {
        assert!(parse_characters("").is_err());
        assert!(parse_characters("Ab").is_err()); // curto demais
        assert!(parse_characters("ThirteenChars").is_err()); // 13 > 12
        assert!(parse_characters("bad name").is_err());
        assert!(parse_characters("Nome:mago").is_err()); // papel desconhecido
        assert!(parse_characters("Nome:").is_err()); // papel vazio
        assert!(parse_characters("Aaa,,Bbb").is_err()); // entrada vazia
        let dup = parse_characters("Vang,Other,Vang").unwrap_err();
        assert!(dup.contains("Vang"), "mensagem deve nomear o duplicado: {dup}");
        assert!(parse_characters("Vang,vang").is_ok()); // duplicata é exata (case-sensitive)
        assert!(parse_characters("Aaa,Bbb,Ccc,Ddd,Eee").is_ok());
        assert!(parse_characters("Aaa,Bbb,Ccc,Ddd,Eee,Fff").is_err());
    }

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
