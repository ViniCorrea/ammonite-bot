use crate::models::TaskKind;

// Perfil de personagem = a "especialidade" que o coordenador (L3b) atribuirá no futuro.
// Diz quais tipos de task este personagem aceita, em ORDEM DE PREFERÊNCIA, e o PAPEL (slice 5),
// que enviesa as metas da L1 (ver brain::utility: ROLE_GATHER_SCORE / ROLE_TRAIN_SCORE).
// Seam da opção C (escolha por custo/benefício): a lista vira peso/desempate, não regra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterProfile {
    task_kinds: Vec<TaskKind>,
    role: Role,
}

impl Default for CharacterProfile {
    // Padrão = comportamento atual do bot (generalista): só tasks de monstros, sem viés de papel.
    fn default() -> Self { CharacterProfile::for_role(Role::Generalist) }
}

impl CharacterProfile {
    // Lista explícita (ex.: ARTIFACTSMMO_TASK_TYPES): papel generalista (sem viés).
    pub fn new(task_kinds: Vec<TaskKind>) -> Self { CharacterProfile { task_kinds, role: Role::Generalist } }

    // "monsters" | "items,monsters" ... Vazio ou item inválido → Err com mensagem pronta p/ log.
    pub fn from_csv(csv: &str) -> Result<Self, String> {
        let kinds = csv.split(',').map(|p| p.parse::<TaskKind>()).collect::<Result<Vec<_>, _>>()?;
        Ok(CharacterProfile::new(kinds))
    }

    // Perfil por papel (slice 5): tipos de task padrão do papel + o próprio papel.
    pub fn for_role(role: Role) -> Self {
        CharacterProfile { task_kinds: role.default_task_kinds().to_vec(), role }
    }

    pub fn task_kinds(&self) -> &[TaskKind] { &self.task_kinds }
    pub fn accepts(&self, kind: TaskKind) -> bool { self.task_kinds.contains(&kind) }
    pub fn role(&self) -> Role { self.role }
}

// Papel do personagem (slice 5, multi-personagem). O papel só ENVIESA (não proíbe): um minerador
// ainda luta, aceita tasks e persegue gear; só ganha uma faixa de score própria para minerar e
// treinar mining quando nada mais prioritário existe (ver brain::utility).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role { Fighter, Miner, Woodcutter, Crafter, Generalist }

impl Role {
    /// Nome do papel, o mesmo que `ARTIFACTSMMO_CHARACTERS` aceita.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Fighter => "fighter",
            Role::Miner => "miner",
            Role::Woodcutter => "woodcutter",
            Role::Crafter => "crafter",
            Role::Generalist => "generalist",
        }
    }

    // Skills "da profissão": a coleta (Miner/Woodcutter) e o treino de papel (todos menos
    // Fighter/Generalist, que ficam idênticos à slice 4) só olham estas.
    pub fn primary_skills(self) -> &'static [&'static str] {
        match self {
            Role::Miner => &["mining"],
            Role::Woodcutter => &["woodcutting"],
            Role::Crafter => &["weaponcrafting", "gearcrafting", "jewelrycrafting"],
            Role::Fighter | Role::Generalist => &[],
        }
    }

    // Quadro de pedidos (slice 5, Task 4): papéis de PROFISSÃO atendem pedidos de outros
    // personagens (fabricam o item pedido e o deixam no banco). Fighter/Generalist nunca produzem
    // (só pedem) — com 1 personagem (Generalist) o quadro fica inerte.
    pub fn produces(self) -> bool { matches!(self, Role::Miner | Role::Woodcutter | Role::Crafter) }

    // Tipos de task aceitos por padrão, em ordem de preferência. Papéis de profissão só pegam
    // tasks de ITEM (usam a profissão): com tasks de monstros, um minerador novo (0 tasks_coin →
    // sem task de item) aceitaria uma de monstros e a luta da task (0.58) venceria a coleta do
    // papel (0.505) por horas. O lutador e o generalista ficam no padrão de hoje.
    pub fn default_task_kinds(self) -> &'static [TaskKind] {
        match self {
            Role::Fighter | Role::Generalist => &[TaskKind::Monsters],
            Role::Miner | Role::Woodcutter | Role::Crafter => &[TaskKind::Items],
        }
    }
}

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
        // Generalista = o padrão de hoje.
        assert_eq!(CharacterProfile::for_role(Role::Generalist), CharacterProfile::default());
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
    fn role_profiles_default_task_kinds() {
        use TaskKind::{Items, Monsters};
        assert_eq!(CharacterProfile::for_role(Role::Fighter).task_kinds(), &[Monsters]);
        assert_eq!(CharacterProfile::for_role(Role::Generalist).task_kinds(), &[Monsters]);
        // Papéis de profissão NÃO pegam tasks de monstros (a luta da task, 0.58, roubaria o tempo
        // da coleta do papel, 0.505, por horas); sem tasks_coin eles simplesmente não pegam task.
        for r in [Role::Miner, Role::Woodcutter, Role::Crafter] {
            assert_eq!(CharacterProfile::for_role(r).task_kinds(), &[Items], "{r:?}");
            assert!(!CharacterProfile::for_role(r).accepts(Monsters));
            assert_eq!(CharacterProfile::for_role(r).role(), r);
        }
        assert_eq!(CharacterProfile::default().role(), Role::Generalist);
        assert_eq!(CharacterProfile::from_csv("items").unwrap().role(), Role::Generalist);
        assert_eq!(Role::Miner.primary_skills(), &["mining"]);
        assert_eq!(Role::Woodcutter.primary_skills(), &["woodcutting"]);
        assert_eq!(Role::Crafter.primary_skills(), &["weaponcrafting", "gearcrafting", "jewelrycrafting"]);
        assert!(Role::Fighter.primary_skills().is_empty() && Role::Generalist.primary_skills().is_empty());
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
