use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Character {
    pub name: String,
    // Conta dona do personagem (a API manda `account`). A economia usa para excluir as ordens
    // PRÓPRIAS do book do GE (nunca "comprar de si mesmo"). serde(default): shapes legados → "";
    // com "" a economia fica desligada (sem saber a conta, não dá para excluir as próprias).
    #[serde(default)]
    pub account: String,
    pub level: i32,
    // XP de combate atual e do próximo nível (a API manda `xp`/`max_xp`). O planejador de
    // conquistas (combat_level) usa. serde(default) → 0 nos shapes legados.
    #[serde(default)] pub xp: i32,
    #[serde(default)] pub max_xp: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub x: i32,
    pub y: i32,
    // Aparência e camada do mapa: só a UI usa (cena do cartão). serde(default) → "".
    #[serde(default)] pub skin: String,
    #[serde(default)] pub layer: String,
    #[serde(default)]
    pub gold: i32,
    // #[serde(default)]: a API sempre manda estes, mas o default deixa o struct
    // desserializar o shape ANTIGO (sem inventário) — os testes/mocks legados que
    // emitem só name/level/hp/... continuam válidos. Em C# seria um valor default
    // via [JsonIgnore]/init; em Python um Field(default_factory=list); em JS um
    // `?? []`. Aqui serde(default) usa Default::Vec (vazio) e 0.
    #[serde(default)]
    pub inventory: Vec<InventorySlot>,
    #[serde(default)]
    pub inventory_max_items: i32,
    // Stats elementais de combate (ordem canônica fire/earth/water/air). serde(default):
    // preserva a desserialização do shape antigo (mocks/testes sem esses campos) — i32→0,
    // o que faz CombatStats "não vencer nada" e mantém os testes legados verdes.
    // PERF: oito i32 inline no struct — zero heap, copiados junto com o resto do
    // Character que já circula por valor. Irrelevante (bot I/O-bound pelo cooldown).
    #[serde(default)] pub attack_fire: i32,
    #[serde(default)] pub attack_earth: i32,
    #[serde(default)] pub attack_water: i32,
    #[serde(default)] pub attack_air: i32,
    #[serde(default)] pub res_fire: i32,
    #[serde(default)] pub res_earth: i32,
    #[serde(default)] pub res_water: i32,
    #[serde(default)] pub res_air: i32,
    // Task ativa (Tasks Master). Sem task a API manda "" / "" / 0 / 0. serde(default)
    // preserva os mocks/shapes legados que não trazem esses campos.
    #[serde(default)] pub task: String,
    #[serde(default)] pub task_type: String,
    #[serde(default)] pub task_progress: i32,
    #[serde(default)] pub task_total: i32,
    // Instante (ISO) em que o cooldown atual termina; a telemetria usa. serde(default) → "".
    #[serde(default)] pub cooldown_expiration: String,
    // Slots de equipamento ("" = vazio). serde(default) preserva os shapes legados.
    #[serde(default)] pub weapon_slot: String,
    #[serde(default)] pub shield_slot: String,
    #[serde(default)] pub helmet_slot: String,
    #[serde(default)] pub body_armor_slot: String,
    #[serde(default)] pub leg_armor_slot: String,
    #[serde(default)] pub boots_slot: String,
    #[serde(default)] pub ring1_slot: String,
    #[serde(default)] pub ring2_slot: String,
    #[serde(default)] pub amulet_slot: String,
    #[serde(default)] pub artifact1_slot: String,
    #[serde(default)] pub artifact2_slot: String,
    #[serde(default)] pub artifact3_slot: String,
    #[serde(default)] pub utility1_slot: String,
    #[serde(default)] pub utility1_slot_quantity: i32,
    #[serde(default)] pub utility2_slot: String,
    #[serde(default)] pub utility2_slot_quantity: i32,
    #[serde(default)] pub bag_slot: String,
    #[serde(default)] pub rune_slot: String,
    // Totais de combate (INCLUEM o gear vestido).
    #[serde(default)] pub dmg: i32,
    #[serde(default)] pub dmg_fire: i32,
    #[serde(default)] pub dmg_earth: i32,
    #[serde(default)] pub dmg_water: i32,
    #[serde(default)] pub dmg_air: i32,
    #[serde(default)] pub critical_strike: i32,
    #[serde(default)] pub initiative: i32,
    #[serde(default)] pub haste: i32,
    #[serde(default)] pub prospecting: i32,
    #[serde(default)] pub wisdom: i32,
    #[serde(default)] pub threat: i32,
    // Nível por skill (a API manda `<skill>_level`). serde(default) → 0 nos shapes legados.
    #[serde(default)] pub mining_level: i32,
    #[serde(default)] pub woodcutting_level: i32,
    #[serde(default)] pub fishing_level: i32,
    #[serde(default)] pub cooking_level: i32,
    #[serde(default)] pub alchemy_level: i32,
    #[serde(default)] pub weaponcrafting_level: i32,
    #[serde(default)] pub gearcrafting_level: i32,
    #[serde(default)] pub jewelrycrafting_level: i32,
    // XP atual e XP do próximo nível por skill (`<skill>_xp` / `<skill>_max_xp`).
    // serde(default) → 0 nos shapes legados. PERF: 16 i32 inline, zero heap.
    #[serde(default)] pub mining_xp: i32,
    #[serde(default)] pub mining_max_xp: i32,
    #[serde(default)] pub woodcutting_xp: i32,
    #[serde(default)] pub woodcutting_max_xp: i32,
    #[serde(default)] pub fishing_xp: i32,
    #[serde(default)] pub fishing_max_xp: i32,
    #[serde(default)] pub cooking_xp: i32,
    #[serde(default)] pub cooking_max_xp: i32,
    #[serde(default)] pub alchemy_xp: i32,
    #[serde(default)] pub alchemy_max_xp: i32,
    #[serde(default)] pub weaponcrafting_xp: i32,
    #[serde(default)] pub weaponcrafting_max_xp: i32,
    #[serde(default)] pub gearcrafting_xp: i32,
    #[serde(default)] pub gearcrafting_max_xp: i32,
    #[serde(default)] pub jewelrycrafting_xp: i32,
    #[serde(default)] pub jewelrycrafting_max_xp: i32,
}

// Níveis por skill, Copy: o recorte que a L1 precisa p/ decidir viabilidade de tasks.
// PERF: 8 i32 inline, zero heap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Skills {
    pub mining: i32, pub woodcutting: i32, pub fishing: i32, pub cooking: i32,
    pub alchemy: i32, pub weaponcrafting: i32, pub gearcrafting: i32, pub jewelrycrafting: i32,
}

impl Skills {
    // Skill desconhecida → 0 (nunca satisfaz um requisito de nível >= 1).
    // Nomes de skill reconhecidos por `level` (distingue "skill desconhecida" de "nível 0").
    pub const KNOWN: [&'static str; 8] = ["mining", "woodcutting", "fishing", "cooking",
        "alchemy", "weaponcrafting", "gearcrafting", "jewelrycrafting"];

    /// Troca o nível de `skill` (desconhecida → nada).
    pub fn set(&mut self, skill: &str, level: i32) {
        let slot = match skill {
            "mining" => &mut self.mining, "woodcutting" => &mut self.woodcutting, "fishing" => &mut self.fishing,
            "cooking" => &mut self.cooking, "alchemy" => &mut self.alchemy,
            "weaponcrafting" => &mut self.weaponcrafting, "gearcrafting" => &mut self.gearcrafting,
            "jewelrycrafting" => &mut self.jewelrycrafting,
            _ => return,
        };
        *slot = level;
    }

    pub fn level(&self, skill: &str) -> i32 {
        match skill {
            "mining" => self.mining, "woodcutting" => self.woodcutting, "fishing" => self.fishing,
            "cooking" => self.cooking, "alchemy" => self.alchemy,
            "weaponcrafting" => self.weaponcrafting, "gearcrafting" => self.gearcrafting,
            "jewelrycrafting" => self.jewelrycrafting,
            _ => 0,
        }
    }
}

// Código do item-moeda das tasks (reserva exigida p/ aceitar tasks de item, custo do cancel).
pub const TASKS_COIN: &str = "tasks_coin";
/// Slots (códigos distintos) da mochila de todo personagem; o total de itens é à parte.
pub const INVENTORY_SLOTS: usize = 20;

// Reserva de tasks_coin mantida no inventário pelo depósito: o bastante para cancelar uma task
// (custa 1) e ainda manter o 1 coin que a aceitação de task de item exige. O excedente vai ao banco.
pub const TASKS_COIN_RESERVE: i32 = 2;

// Tipo de task = qual Tasks Master a emite. Valores literais da API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind { Monsters, Items }

impl TaskKind {
    pub fn as_str(&self) -> &'static str {
        match self { TaskKind::Monsters => "monsters", TaskKind::Items => "items" }
    }
}

impl std::str::FromStr for TaskKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim() {
            "monsters" => Ok(TaskKind::Monsters),
            "items" => Ok(TaskKind::Items),
            other => Err(format!("tipo de task desconhecido: '{}' (use monsters|items)", other)),
        }
    }
}

// Visão emprestada da task ativa do personagem (sem alocar).
// PERF: só empresta &str do Character — zero cópia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveTask<'a> {
    pub code: &'a str,
    pub kind: Option<TaskKind>, // None se a API mandar um tipo que não conhecemos
    pub progress: i32,
    pub total: i32,
}

impl ActiveTask<'_> {
    // total > 0: uma task sem total (estado vazio/legado) nunca conta como concluída.
    pub fn is_done(&self) -> bool { self.total > 0 && self.progress >= self.total }
}

// Recorte enxuto dos stats que o estimador de combate precisa — desacopla a
// função pura do Character inteiro e evita passar 8 argumentos soltos. Copy: o
// estimador raciocina sobre uma cópia barata (arrays de i32 inline, zero heap).
// `hp` é o HP ATUAL (não max_hp): lutar com vida parcial reduz a margem de vitória.
// PERF: [i32; 4] é inline no struct (não Vec) — sem alocação, Copy trivial.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CombatStats {
    pub attack: [i32; 4], // [fire, earth, water, air]
    pub res: [i32; 4],    // [fire, earth, water, air]
    pub hp: i32,          // HP ATUAL
    // Extras do simulador (0 = ausente): bônus de dano global/elementar (%), crítico (%),
    // iniciativa e HP máximo (desempate de quem age primeiro).
    pub dmg: i32,
    pub dmg_el: [i32; 4],
    pub crit: i32,
    pub initiative: i32,
    pub max_hp: i32,
    // Antídoto equipado (poção de utilidade): quanto veneno tira por turno e quantos usos.
    pub antipoison: i32,
    pub antipoison_uses: i32,
}

// Um slot do inventário do personagem (parte de GET /characters). A API manda o
// inventário como uma lista de slots de tamanho fixo; slots vazios vêm com
// code "" e quantity 0. Campos extras que a API mande são ignorados pelo serde.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventorySlot {
    pub slot: i32,
    pub code: String,
    pub quantity: i32,
}

impl Character {
    // Soma as quantidades de todos os slots. Slots vazios somam 0, então um
    // filtro extra seria desperdício.
    // PERF: itera uma vez sobre o Vec (O(slots), ~<=100), soma i32 → cast p/ u32.
    // Cold path: chamado 1x por tick do `live`, e o bot é I/O-bound pelo cooldown
    // (ver project_cpu_budget_cooldown), então o custo é irrelevante. Em C# seria
    // `inventory.Sum(s => s.quantity)`; em Python `sum(s.quantity for s in inv)`;
    // em JS `inventory.reduce((a,s)=>a+s.quantity,0)`.
    pub fn inv_count(&self) -> u32 {
        self.inventory.iter().map(|s| s.quantity.max(0) as u32).sum()
    }

    // Contagem para decisões de espaço: a API limita a mochila a INVENTORY_SLOTS códigos distintos
    // além do total de itens. Com todos os slots ocupados um código novo dá 497 (saque, compra,
    // drop novo) mesmo abaixo do total → conta como cheia (inv_max), e o Deposit vence.
    // Inventários compactos dos mocks (sem slots vazios, < 20 entradas) caem na soma simples.
    // PERF: 1 passada extra sobre ~20 slots por tick; cold path (I/O-bound pelo cooldown).
    pub fn room_count(&self) -> u32 {
        let sum = self.inv_count();
        let occupied = self.inventory.iter().filter(|s| !s.code.is_empty() && s.quantity > 0).count();
        if occupied >= INVENTORY_SLOTS { sum.max(self.inventory_max_items.max(0) as u32) } else { sum }
    }

    // Espelha inv_count(): soma um único code em vez de todos.
    pub fn quantity_of(&self, code: &str) -> i32 {
        self.inventory.iter().find(|s| s.code == code).map_or(0, |s| s.quantity)
    }

    pub fn skills(&self) -> Skills {
        Skills {
            mining: self.mining_level, woodcutting: self.woodcutting_level, fishing: self.fishing_level,
            cooking: self.cooking_level, alchemy: self.alchemy_level,
            weaponcrafting: self.weaponcrafting_level, gearcrafting: self.gearcrafting_level,
            jewelrycrafting: self.jewelrycrafting_level,
        }
    }

    // XP por skill na ordem de `Skills::KNOWN` (mining, woodcutting, fishing, cooking,
    // alchemy, weaponcrafting, gearcrafting, jewelrycrafting).
    // PERF: copia 16 i32 para um struct Copy de 64 bytes; zero heap.
    pub fn skill_xp(&self) -> crate::world::skills::SkillXp {
        crate::world::skills::SkillXp {
            xp: [self.mining_xp, self.woodcutting_xp, self.fishing_xp, self.cooking_xp,
                 self.alchemy_xp, self.weaponcrafting_xp, self.gearcrafting_xp, self.jewelrycrafting_xp],
            max_xp: [self.mining_max_xp, self.woodcutting_max_xp, self.fishing_max_xp, self.cooking_max_xp,
                     self.alchemy_max_xp, self.weaponcrafting_max_xp, self.gearcrafting_max_xp,
                     self.jewelrycrafting_max_xp],
        }
    }

    // Loadout atual montado a partir dos campos *_slot.
    // PERF: clona 16 Strings (a maioria vazia → sem alocação); cold path.
    pub fn loadout(&self) -> crate::gear::Loadout {
        use crate::gear::Slot;
        let mut l = crate::gear::Loadout::default();
        for (slot, code) in [
            (Slot::Weapon, &self.weapon_slot), (Slot::Shield, &self.shield_slot),
            (Slot::Helmet, &self.helmet_slot), (Slot::BodyArmor, &self.body_armor_slot),
            (Slot::LegArmor, &self.leg_armor_slot), (Slot::Boots, &self.boots_slot),
            (Slot::Ring1, &self.ring1_slot), (Slot::Ring2, &self.ring2_slot),
            (Slot::Amulet, &self.amulet_slot), (Slot::Artifact1, &self.artifact1_slot),
            (Slot::Artifact2, &self.artifact2_slot), (Slot::Artifact3, &self.artifact3_slot),
            (Slot::Utility1, &self.utility1_slot), (Slot::Utility2, &self.utility2_slot),
            (Slot::Bag, &self.bag_slot), (Slot::Rune, &self.rune_slot),
        ] {
            l.set(slot, code.clone());
        }
        l.utility1_qty = self.utility1_slot_quantity;
        l.utility2_qty = self.utility2_slot_quantity;
        l
    }

    // Troca o código de um slot (e a pilha, se utility) e devolve (código antigo, pilha antiga).
    // Pilha antiga = 1 para slots comuns ocupados, 0 se vazio. Usado pelo MockGameClient para
    // espelhar equip/unequip; o bot real nunca escreve slots (a API é a fonte da verdade).
    pub fn set_slot(&mut self, slot: crate::gear::Slot, code: String, quantity: i32) -> (String, i32) {
        use crate::gear::Slot;
        let field = match slot {
            Slot::Weapon => &mut self.weapon_slot, Slot::Shield => &mut self.shield_slot,
            Slot::Helmet => &mut self.helmet_slot, Slot::BodyArmor => &mut self.body_armor_slot,
            Slot::LegArmor => &mut self.leg_armor_slot, Slot::Boots => &mut self.boots_slot,
            Slot::Ring1 => &mut self.ring1_slot, Slot::Ring2 => &mut self.ring2_slot,
            Slot::Amulet => &mut self.amulet_slot, Slot::Artifact1 => &mut self.artifact1_slot,
            Slot::Artifact2 => &mut self.artifact2_slot, Slot::Artifact3 => &mut self.artifact3_slot,
            Slot::Utility1 => &mut self.utility1_slot, Slot::Utility2 => &mut self.utility2_slot,
            Slot::Bag => &mut self.bag_slot, Slot::Rune => &mut self.rune_slot,
        };
        let old = std::mem::replace(field, code);
        let old_qty = match slot {
            Slot::Utility1 => std::mem::replace(&mut self.utility1_slot_quantity, quantity),
            Slot::Utility2 => std::mem::replace(&mut self.utility2_slot_quantity, quantity),
            _ => i32::from(!old.is_empty()),
        };
        (old, old_qty)
    }

    // Totais da payload (incluem gear). hp = max_hp.
    pub fn gear_totals(&self) -> crate::gear::GearStats {
        crate::gear::GearStats {
            hp: self.max_hp,
            attack: [self.attack_fire, self.attack_earth, self.attack_water, self.attack_air],
            dmg: self.dmg,
            dmg_el: [self.dmg_fire, self.dmg_earth, self.dmg_water, self.dmg_air],
            res: [self.res_fire, self.res_earth, self.res_water, self.res_air],
            crit: self.critical_strike, initiative: self.initiative, haste: self.haste,
            prospecting: self.prospecting, wisdom: self.wisdom, threat: self.threat,
        }
    }

    // Stats SEM gear: totais menos os efeitos dos itens vestidos (desconhecidos no
    // catálogo são ignorados), truncado em >= 0.
    pub fn base_stats<'k>(&self, k_items: &dyn Fn(&str) -> Option<&'k crate::world::models::Item>) -> crate::gear::GearStats {
        let l = self.loadout();
        let worn = crate::gear::Slot::ALL.iter()
            .map(|s| l.get(*s))
            .filter(|c| !c.is_empty())
            .filter_map(|c| k_items(c))
            .fold(crate::gear::GearStats::default(), |acc, it| acc + it.gear_stats());
        (self.gear_totals() - worn).clamped_min0()
    }

    // None quando não há task ativa (`task` vazio).
    pub fn active_task(&self) -> Option<ActiveTask<'_>> {
        if self.task.is_empty() { return None; }
        Some(ActiveTask {
            code: &self.task,
            kind: self.task_type.parse().ok(),
            progress: self.task_progress,
            total: self.task_total,
        })
    }

    // Extrai os stats de combate na ordem canônica [fire,earth,water,air]. hp = HP atual.
    // PERF: constrói um CombatStats Copy (arrays inline) — zero alocação, O(1).
    pub fn combat_stats(&self) -> CombatStats {
        CombatStats {
            attack: [self.attack_fire, self.attack_earth, self.attack_water, self.attack_air],
            res: [self.res_fire, self.res_earth, self.res_water, self.res_air],
            hp: self.hp,
            dmg: self.dmg,
            dmg_el: [self.dmg_fire, self.dmg_earth, self.dmg_water, self.dmg_air],
            crit: self.critical_strike,
            initiative: self.initiative,
            max_hp: self.max_hp,
            // Antídoto precisa do catálogo de itens: ver brain::loadout::loadout_stats.
            antipoison: 0,
            antipoison_uses: 0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Cooldown {
    pub total_seconds: i64,
    pub remaining_seconds: i64,
    pub expiration: String, // o parse do timestamp isolado em game.rs onde o cooldown de fato acontece
    pub reason: String,
}

// Núcleo comum de toda resposta de AÇÃO com personagem singular: cooldown +
// character + um payload T específico da ação. `#[serde(flatten)]` hasteia os
// campos de T para o mesmo nível de cooldown/character — é o que deixa um só
// genérico cobrir chaves diferentes (details, items/bank...) por ação.
// PERF: monomorfização — o compilador gera uma versão especializada por T
// (ActionData<Empty>, ActionData<SkillPayload>, ...), zero custo de dispatch.
#[derive(Debug, Clone, Deserialize)]
pub struct ActionData<T> {
    pub cooldown: Cooldown,
    pub character: Character,
    #[serde(flatten)]
    pub extra: T,
}

// Payload vazio para as ações sem dado extra (move/gather/rest/deposit). Struct
// de chaves vazias (`{}`), não unit struct: o flatten precisa desserializar de um
// map, e um struct vazio aceita qualquer map ignorando as chaves.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Empty {}

// {code, quantity} — aparece em vários payloads (DropSchema e SimpleItemSchema da
// API são estruturalmente idênticas). Unificado aqui por DRY.
// PERF: `code` aloca uma String na desserialização — cold path (1 por item por
// resposta de ação), amortiza a ~zero (ADR-0004).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemStack {
    pub code: String,
    pub quantity: i32,
}

// task/new: `task` descreve a task sorteada; o character já vem com os campos task*.
#[derive(Debug, Clone, Deserialize)]
pub struct TaskInfo { pub code: String, #[serde(rename = "type")] pub type_: String, pub total: i32 }
#[derive(Debug, Clone, Deserialize)]
pub struct TaskPayload { pub task: TaskInfo }
pub type TaskData = ActionData<TaskPayload>;
// task/complete: shape real ainda não verificado ao vivo → leniente (Empty ignora o resto).
pub type TaskCompleteData = ActionData<Empty>;
// task/trade: o `trade {code, quantity}` extra é ignorado; o character traz o task_progress novo.
pub type TaskTradeData = ActionData<Empty>;
// task/cancel: cooldown + character (task zerada, 1 coin a menos).
pub type TaskCancelData = ActionData<Empty>;

// equip: `items` extra da resposta é ignorado (Empty); o character vem com o novo weapon_slot.
pub type EquipData = ActionData<Empty>;
// unequip: mesma forma da resposta de equip.
pub type UnequipData = ActionData<Empty>;

// use: o `item` extra da resposta é ignorado; o character vem com o inventário/HP novos.
pub type UseData = ActionData<Empty>;

pub type MoveData    = ActionData<Empty>;
// Gather usa o MESMO SkillDataSchema que craft (details{xp, items}) — antes
// descartava xp/items via ActionData<Empty>, silenciosamente (o flatten num
// struct vazio ignora chaves extras). Passa a capturar, como CraftData já fazia.
pub type GatherData  = ActionData<SkillPayload>;
pub type RestData    = ActionData<RestPayload>;
pub type DepositData = ActionData<Empty>;

// --- craft (SkillDataSchema) ---
// PERF: `details` e os campos de SkillInfo alocam (String dentro de ItemStack,
// Vec) na desserialização — cold path (1 resposta por ação), amortiza a ~zero
// (ADR-0004).
#[derive(Debug, Clone, Deserialize)]
pub struct SkillPayload { pub details: SkillInfo }
#[derive(Debug, Clone, Deserialize)]
pub struct SkillInfo { pub xp: i32, pub items: Vec<ItemStack> }

// --- rest (CharacterRestDataSchema) --- hp_restored é obrigatório e fica no
// nível raiz da resposta (não aninhado em `details` como craft/gather).
#[derive(Debug, Clone, Deserialize)]
pub struct RestPayload { pub hp_restored: i32 }

// --- recycle (RecyclingDataSchema) ---
// PERF: `details` aloca (Vec<ItemStack>) na desserialização — cold path (1 por
// ação), amortiza a ~zero (ADR-0004).
#[derive(Debug, Clone, Deserialize)]
pub struct RecyclePayload { pub details: RecyclingItems }
// openapi marca só `items` como required; enhanced/gold são #[serde(default)] pela
// MESMA razão defensiva de Character.inventory — se a API omitir um deles, o struct
// ainda desserializa (bool→false, i32→0) em vez de abortar o RecycleData inteiro.
#[derive(Debug, Clone, Deserialize)]
pub struct RecyclingItems {
    pub items: Vec<ItemStack>,
    #[serde(default)]
    pub enhanced: bool,
    #[serde(default)]
    pub gold: i32,
}

// --- withdraw (BankItemTransactionSchema, simétrico ao deposit) ---
// PERF: dois Vec<ItemStack> por resposta — cold path (1 por ação), amortiza a
// ~zero (ADR-0004).
#[derive(Debug, Clone, Deserialize)]
pub struct BankPayload { pub items: Vec<ItemStack>, pub bank: Vec<ItemStack> }

pub type CraftData    = ActionData<SkillPayload>;
pub type RecycleData  = ActionData<RecyclePayload>;
pub type WithdrawData = ActionData<BankPayload>;

// --- mercado (slice 4): GE, NPC e ouro no banco — shapes do OpenAPI ---
// Todos são cooldown + character + um payload; reusam o genérico ActionData<T>.
// PERF: cada payload aloca 1–3 Strings por resposta — cold path (1 por ação), ADR-0004.

// GETransactionSchema — `order` de grandexchange/buy, /cancel e /fill.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeTransaction {
    pub id: String,
    pub code: String,
    pub quantity: i32,
    pub price: i32,
    pub total_price: i32,
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeTransactionPayload { pub order: GeTransaction }
// buy (compra de uma ordem de VENDA), cancel (devolve itens/ouro) e fill (vende numa ordem de COMPRA).
pub type GeTransactionData = ActionData<GeTransactionPayload>;

// GEOrderCreatedSchema — `order` de create_sell_order e create_buy_order.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeOrderCreated {
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    pub code: String,
    pub quantity: i32,
    pub price: i32,
    pub total_price: i32,
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeOrderCreatedPayload { pub order: GeOrderCreated }
// create_sell_order (itens saem do inventário na criação) e create_buy_order (ouro fica retido).
pub type GeOrderCreatedData = ActionData<GeOrderCreatedPayload>;

// NpcItemTransactionSchema — `transaction` de npc/buy e npc/sell.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NpcTransaction {
    pub code: String,
    pub quantity: i32,
    pub currency: String,
    pub price: i32,
    pub total_price: i32,
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NpcTransactionPayload { pub transaction: NpcTransaction }
pub type NpcTransactionData = ActionData<NpcTransactionPayload>;

// GoldSchema — `bank` de bank/deposit/gold e bank/withdraw/gold: o saldo de ouro do BANCO após a ação.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GoldAmount { pub quantity: i32 }
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BankGoldPayload { pub bank: GoldAmount }
pub type BankGoldData = ActionData<BankGoldPayload>;

// GET /my/bank (BankSchema): o OURO do banco (onde a venda de uma ordem no GE é creditada — visto
// ao vivo na Task 6) + capacidade. serde(default): campo ausente não derruba a leitura.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankDetails {
    #[serde(default)] pub slots: i32,
    #[serde(default)] pub expansions: i32,
    #[serde(default)] pub next_expansion_cost: i32,
    #[serde(default)] pub gold: i32,
}

// --- fight: EXCEÇÃO ao genérico (multi-personagem, sem character singular) ---
#[derive(Debug, Clone, Deserialize)]
pub struct FightData {
    pub cooldown: Cooldown,
    pub fight: FightResult,
    pub characters: Vec<Character>, // party; bot solo → 1 elemento
}
// PERF: `result`/`opponent` (String) e `logs`/`characters` (Vec) alocam na
// desserialização — cold path (1 por fight), amortiza a ~zero (ADR-0004).
#[derive(Debug, Clone, Deserialize)]
pub struct FightResult {
    pub result: String,            // "win" | "loss"
    pub turns: i32,
    pub opponent: String,
    pub logs: Vec<String>,
    pub characters: Vec<FightCharResult>,
}
// PERF: `character_name` (String) e `drops` (Vec<ItemStack>) alocam na
// desserialização — cold path, amortiza a ~zero (ADR-0004).
#[derive(Debug, Clone, Deserialize)]
pub struct FightCharResult {
    pub character_name: String,
    pub xp: i32,
    pub gold: i32,
    pub drops: Vec<ItemStack>,
    pub final_hp: i32,
}

// wrapper do formato {"data": ...} que toda resposta da API usa;
// ao ser genérico, o Rust gera uma versão especializada por tipo (Envelope<Character>, Envelope<MoveData>, ...) em tempo de compilação
#[derive(Debug, Deserialize)]
pub struct Envelope<T> {
    pub data: T,
}



#[cfg(test)]
mod tests {
    use super::*;

    fn char_with_task(task: &str, kind: &str, progress: i32, total: i32) -> Character {
        Character { task: task.into(), task_type: kind.into(), task_progress: progress, task_total: total, ..Default::default() }
    }

    fn worn_item(code: &str, effects: Vec<crate::world::models::Effect>) -> crate::world::models::Item {
        crate::world::models::Item {
            code: code.into(), name: code.into(), level: 1, type_: "helmet".into(), subtype: "".into(),
            craft: None, effects, conditions: vec![],
        }
    }

    #[test]
    fn character_deserializes_all_slots_and_loadout() {
        let j = r#"{"name":"a","level":1,"hp":1,"max_hp":50,"x":0,"y":0,
            "helmet_slot":"copper_helmet","utility1_slot":"small_health_potion","utility1_slot_quantity":5,
            "ring2_slot":"iron_ring","dmg":3,"dmg_fire":2,"critical_strike":5,"initiative":100,
            "haste":1,"prospecting":10,"wisdom":4,"threat":0}"#;
        let c: Character = serde_json::from_str(j).unwrap();
        let l = c.loadout();
        use crate::gear::Slot;
        assert_eq!(l.get(Slot::Helmet), "copper_helmet");
        assert_eq!(l.get(Slot::Utility1), "small_health_potion");
        assert_eq!((l.utility1_qty, l.utility2_qty), (5, 0));
        assert_eq!(l.get(Slot::Ring2), "iron_ring");
        assert_eq!(l.get(Slot::Weapon), "");
        let t = c.gear_totals();
        assert_eq!((t.hp, t.dmg, t.dmg_el[0], t.crit, t.initiative, t.prospecting), (50, 3, 2, 5, 100, 10));
    }

    #[test]
    fn base_stats_subtract_worn_items_and_never_go_negative() {
        use crate::world::models::Effect;
        let helmet = worn_item("copper_helmet", vec![
            Effect { code: "hp".into(), value: 20 }, Effect { code: "dmg".into(), value: 3 }]);
        let c = Character { max_hp: 120, dmg: 2, helmet_slot: "copper_helmet".into(), ..Default::default() };
        let items: std::collections::HashMap<String, crate::world::models::Item> =
            [("copper_helmet".to_string(), helmet)].into_iter().collect();
        let b = c.base_stats(&|code| items.get(code));
        assert_eq!(b.hp, 100);
        assert_eq!(b.dmg, 0); // 2 - 3 = -1 → 0
    }

    #[test]
    fn base_stats_ignores_unknown_worn_item() {
        let c = Character { max_hp: 120, helmet_slot: "mystery".into(), ..Default::default() };
        let b = c.base_stats(&|_| None);
        assert_eq!(b.hp, 120);
    }

    #[test]
    fn character_deserializes_skill_xp() {
        let j = r#"{"name":"a","level":5,"hp":1,"max_hp":50,"x":0,"y":0,
            "mining_xp":1,"mining_max_xp":150,"woodcutting_xp":243,"woodcutting_max_xp":350,
            "fishing_xp":13,"fishing_max_xp":150,"cooking_xp":38,"cooking_max_xp":150,
            "alchemy_xp":0,"alchemy_max_xp":150,"weaponcrafting_xp":30,"weaponcrafting_max_xp":250,
            "gearcrafting_xp":61,"gearcrafting_max_xp":150,"jewelrycrafting_xp":2,"jewelrycrafting_max_xp":150}"#;
        let c: Character = serde_json::from_str(j).unwrap();
        let x = c.skill_xp();
        // Ordem = Skills::KNOWN (mining, woodcutting, fishing, cooking, alchemy, weapon, gear, jewelry).
        assert_eq!(x.xp, [1, 243, 13, 38, 0, 30, 61, 2]);
        assert_eq!(x.max_xp, [150, 350, 150, 150, 150, 250, 150, 150]);
        // Shape legado (sem os campos) continua desserializando, com zeros.
        let legacy: Character = serde_json::from_str(r#"{"name":"a","level":1,"hp":1,"max_hp":1,"x":0,"y":0}"#).unwrap();
        assert_eq!(legacy.skill_xp(), crate::world::skills::SkillXp::default());
    }

    #[test]
    fn skills_level_lookup_and_unknown_is_zero() {
        let c = Character { mining_level: 7, alchemy_level: 5, ..Default::default() };
        let s = c.skills();
        assert_eq!((s.level("mining"), s.level("alchemy"), s.level("fishing"), s.level("bogus")), (7, 5, 0, 0));
    }

    #[test]
    fn active_task_none_when_task_empty() {
        assert!(Character::default().active_task().is_none());
    }

    #[test]
    fn active_task_reports_progress_and_kind() {
        let c = char_with_task("chicken", "monsters", 3, 107);
        let t = c.active_task().unwrap();
        assert_eq!((t.code, t.kind, t.progress, t.total), ("chicken", Some(TaskKind::Monsters), 3, 107));
        assert!(!t.is_done());
    }

    #[test]
    fn active_task_done_when_progress_reaches_total() {
        assert!(char_with_task("chicken", "monsters", 107, 107).active_task().unwrap().is_done());
    }

    #[test]
    fn active_task_with_zero_total_is_never_done() {
        assert!(!char_with_task("chicken", "monsters", 0, 0).active_task().unwrap().is_done());
    }

    #[test]
    fn character_reads_account_name_or_defaults_to_empty() {
        // Conta do personagem (exclusão das ordens próprias no GE). Shape legado sem o campo → "".
        let c: Character = serde_json::from_str(r#"{"name":"a","account":"Vangorime","level":1,"hp":1,"max_hp":1,"x":0,"y":0}"#).unwrap();
        assert_eq!(c.account, "Vangorime");
        let c: Character = serde_json::from_str(r#"{"name":"a","level":1,"hp":1,"max_hp":1,"x":0,"y":0}"#).unwrap();
        assert_eq!(c.account, "");
    }

    #[test]
    fn character_without_task_fields_deserializes_with_defaults() {
        let c: Character = serde_json::from_str(r#"{"name":"a","level":1,"hp":1,"max_hp":1,"x":0,"y":0}"#).unwrap();
        assert!(c.active_task().is_none());
    }

    #[test]
    fn task_kind_parses_and_rejects_unknown() {
        assert_eq!("monsters".parse::<TaskKind>(), Ok(TaskKind::Monsters));
        assert_eq!(" items ".parse::<TaskKind>(), Ok(TaskKind::Items));
        assert!("bogus".parse::<TaskKind>().is_err());
        assert_eq!(TaskKind::Monsters.as_str(), "monsters");
    }

    #[test]
    fn task_data_deserializes_real_task_new_shape() {
        let json = r#"{"cooldown":{"total_seconds":3,"remaining_seconds":3,"started_at":"t","expiration":"t","reason":"task"},
            "task":{"code":"chicken","type":"monsters","total":107,"rewards":{"items":[{"code":"tasks_coin","quantity":3}],"gold":200}},
            "character":{"name":"A","level":2,"hp":1,"max_hp":1,"x":1,"y":2,"task":"chicken","task_type":"monsters","task_progress":0,"task_total":107}}"#;
        let d: TaskData = serde_json::from_str(json).unwrap();
        assert_eq!((d.extra.task.code.as_str(), d.extra.task.total), ("chicken", 107));
        assert_eq!(d.character.active_task().unwrap().total, 107);
    }

    #[test]
    fn deserializes_character_from_api_shape() {
        let json = r#"{
            "name": "Aeloria",
            "level": 5,
            "hp": 80,
            "max_hp": 100,
            "x": 3,
            "y": -2
        }"#;
        let character: Character = serde_json::from_str(json).unwrap();
        assert_eq!(character.name, "Aeloria");
        assert_eq!(character.level, 5);
        assert_eq!(character.hp, 80);
        assert_eq!(character.max_hp, 100);
        assert_eq!(character.x, 3);
        assert_eq!(character.y, -2);
    }

    #[test]
    fn deserializes_move_data_with_nested_cooldown_and_character() {
        let json = r#"{
            "cooldown": {
                "total_seconds": 5,
                "remaining_seconds": 5,
                "expiration": "2026-07-20T21:00:05.000Z",
                "reason": "movement"
            },
            "character": {
                "name": "Aeloria",
                "level": 5,
                "hp": 80,
                "max_hp": 100,
                "x": 4,
                "y": -2
            }
        }"#;
        let move_data: MoveData = serde_json::from_str(json).unwrap();
        assert_eq!(move_data.cooldown.total_seconds, 5);
        assert_eq!(move_data.cooldown.reason, "movement");
        assert_eq!(move_data.character.x, 4);
    }

    #[test]
    fn deserializes_gather_data_with_nested_cooldown_and_character() {
        // Gather usa o mesmo SkillDataSchema que craft: `details{xp, items}` é
        // obrigatório na resposta real da API (verificado no openapi.json).
        let json = r#"{
            "cooldown": {
                "total_seconds": 31,
                "remaining_seconds": 31,
                "expiration": "2026-07-20T21:05:00.000Z",
                "reason": "gathering"
            },
            "details": { "xp": 12, "items": [ { "code": "ash_wood", "quantity": 1 } ] },
            "character": {
                "name": "Aeloria",
                "level": 5,
                "hp": 80,
                "max_hp": 100,
                "x": 4,
                "y": -2
            }
        }"#;
        let gather_data: GatherData = serde_json::from_str(json).unwrap();
        assert_eq!(gather_data.cooldown.reason, "gathering");
        assert_eq!(gather_data.character.name, "Aeloria");
        assert_eq!(gather_data.extra.details.xp, 12);
        assert_eq!(gather_data.extra.details.items[0].code, "ash_wood");
    }

    #[test]
    fn desserializa_rest_data() {
        // CharacterRestDataSchema: hp_restored é obrigatório e fica no nível raiz
        // (não aninhado em `details` como craft/gather) — verificado no openapi.json.
        let json = r#"{
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "rest" },
            "hp_restored": 80,
            "character": { "name": "A", "level": 1, "hp": 100, "max_hp": 100, "x": 0, "y": 0 }
        }"#;
        let d: RestData = serde_json::from_str(json).unwrap();
        assert_eq!(d.extra.hp_restored, 80);
        assert_eq!(d.character.hp, 100);
    }

    #[test]
    fn deserializes_envelope_wrapping_any_data_shape() {
        let json = r#"{ "data": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 } }"#;
        let envelope: Envelope<Character> = serde_json::from_str(json).unwrap();
        assert_eq!(envelope.data.name, "Aeloria");
    }

    #[test]
    fn deserializes_character_with_inventory() {
        let json = r#"{
            "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 3, "y": -2,
            "inventory_max_items": 100,
            "inventory": [
                { "slot": 1, "code": "copper_ore", "quantity": 12 },
                { "slot": 2, "code": "", "quantity": 0 },
                { "slot": 3, "code": "ash_wood", "quantity": 8 }
            ]
        }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.inventory_max_items, 100);
        assert_eq!(c.inventory.len(), 3);
        assert_eq!(c.inv_count(), 20); // 12 + 0 + 8
    }

    fn inv_of(occupied: usize, empty: usize, each: i32, max: i32) -> Character {
        let mut slots: Vec<String> = (0..occupied)
            .map(|i| format!(r#"{{ "slot": {}, "code": "item{}", "quantity": {} }}"#, i + 1, i, each))
            .collect();
        slots.extend((0..empty).map(|i| format!(r#"{{ "slot": {}, "code": "", "quantity": 0 }}"#, occupied + i + 1)));
        let json = format!(
            r#"{{ "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0, "inventory_max_items": {}, "inventory": [{}] }}"#,
            max, slots.join(",")
        );
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn all_twenty_slots_taken_counts_as_full_for_room() {
        // Real API (Task 6 of slice 6): 20 distinct codes with 74/110 items → 497 on withdraw/GE
        // buy of a new code. For room decisions the inventory is full.
        let c = inv_of(20, 0, 3, 110);
        assert_eq!(c.inv_count(), 60);
        assert_eq!(c.room_count(), 110);
        // A free slot left: the count is the plain item sum.
        let c = inv_of(19, 1, 3, 110);
        assert_eq!(c.room_count(), 57);
        // Compact mock inventories (no empty entries, fewer than 20): plain sum.
        let c = inv_of(5, 0, 3, 110);
        assert_eq!(c.room_count(), 15);
    }

    #[test]
    fn character_without_inventory_fields_defaults_to_empty() {
        // Regression: the pre-existing character JSON (no inventory keys) must still
        // deserialize — serde(default) fills empty Vec + 0. Guards every other test
        // and the mock helpers that emit the old shape.
        let json = r#"{ "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.inv_count(), 0);
        assert_eq!(c.inventory_max_items, 0);
    }

    #[test]
    fn quantity_of_soma_apenas_o_code_pedido() {
        let json = r#"{
            "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0,
            "inventory": [
                { "slot": 1, "code": "copper_ore", "quantity": 12 },
                { "slot": 2, "code": "ash_wood", "quantity": 8 }
            ]
        }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        assert_eq!(c.quantity_of("copper_ore"), 12);
        assert_eq!(c.quantity_of("ash_wood"), 8);
        assert_eq!(c.quantity_of("nope"), 0);
    }

    #[test]
    fn action_data_empty_ignora_campos_extras_via_flatten() {
        // Resposta real de POST /action/move (CharacterMovementDataSchema): tem
        // destination/path além de cooldown/character. ActionData<Empty> deve
        // desserializar ignorando os extras (flatten num struct vazio = no-op).
        let json = r#"{
            "cooldown": { "total_seconds": 5, "remaining_seconds": 5, "started_at": "2026-07-26T00:00:00Z", "expiration": "2026-07-26T00:00:05Z", "reason": "movement" },
            "destination": { "x": 4, "y": -2, "map_id": 1 },
            "path": [[3,-2],[4,-2]],
            "character": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 4, "y": -2 }
        }"#;
        let data: MoveData = serde_json::from_str(json).unwrap();
        assert_eq!(data.cooldown.total_seconds, 5);
        assert_eq!(data.character.x, 4);
    }

    #[test]
    fn desserializa_craft_data() {
        // SkillDataSchema: cooldown + details{xp, items} + character.
        let json = r#"{
            "cooldown": { "total_seconds": 20, "remaining_seconds": 20, "started_at": "t", "expiration": "t", "reason": "crafting" },
            "details": { "xp": 30, "items": [ { "code": "copper_dagger", "quantity": 1 } ] },
            "character": { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 }
        }"#;
        let d: CraftData = serde_json::from_str(json).unwrap();
        assert_eq!(d.extra.details.xp, 30);
        assert_eq!(d.extra.details.items[0].code, "copper_dagger");
        assert_eq!(d.character.name, "Aeloria");
    }

    #[test]
    fn desserializa_recycle_data() {
        // RecyclingDataSchema: details{items, enhanced, gold}.
        let json = r#"{
            "cooldown": { "total_seconds": 5, "remaining_seconds": 5, "started_at": "t", "expiration": "t", "reason": "recycling" },
            "details": { "items": [ { "code": "copper", "quantity": 2 } ], "enhanced": false, "gold": 0 },
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }"#;
        let d: RecycleData = serde_json::from_str(json).unwrap();
        assert_eq!(d.extra.details.items[0].quantity, 2);
        assert!(!d.extra.details.enhanced);
    }

    #[test]
    fn recycle_data_defaulta_enhanced_e_gold_ausentes() {
        // Regressão do #[serde(default)]: se a API mandar só `items` (enhanced/gold
        // omitidos), o RecycleData ainda desserializa — bool→false, i32→0 — em vez
        // de abortar. Mesma defesa de Character.inventory. Sem os defaults, este
        // from_str falharia com "missing field `enhanced`".
        let json = r#"{
            "cooldown": { "total_seconds": 5, "remaining_seconds": 5, "started_at": "t", "expiration": "t", "reason": "recycling" },
            "details": { "items": [ { "code": "copper", "quantity": 2 } ] },
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }"#;
        let d: RecycleData = serde_json::from_str(json).unwrap();
        assert_eq!(d.extra.details.items[0].quantity, 2);
        assert!(!d.extra.details.enhanced); // default bool
        assert_eq!(d.extra.details.gold, 0); // default i32
    }

    #[test]
    fn desserializa_withdraw_data() {
        // BankItemTransactionSchema: items (o que saiu) + bank (estado do banco).
        let json = r#"{
            "cooldown": { "total_seconds": 3, "remaining_seconds": 3, "started_at": "t", "expiration": "t", "reason": "withdraw" },
            "items": [ { "code": "copper_ore", "quantity": 10 } ],
            "bank":  [ { "code": "copper_ore", "quantity": 90 } ],
            "character": { "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }
        }"#;
        let d: WithdrawData = serde_json::from_str(json).unwrap();
        assert_eq!(d.extra.items[0].quantity, 10);
        assert_eq!(d.extra.bank[0].quantity, 90);
    }

    #[test]
    fn deserializes_character_with_combat_stats() {
        let json = r#"{
            "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0,
            "attack_fire": 12, "attack_earth": 0, "attack_water": 3, "attack_air": 0,
            "res_fire": 5, "res_earth": 0, "res_water": 10, "res_air": 0
        }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        let s = c.combat_stats();
        assert_eq!(s.attack, [12, 0, 3, 0]);
        assert_eq!(s.res, [5, 0, 10, 0]);
        assert_eq!(s.hp, 80); // HP ATUAL, não max_hp
    }

    #[test]
    fn character_without_combat_stats_defaults_to_zero() {
        // Regressão serde(default): o shape antigo (sem stats elementais) ainda
        // desserializa — todos os attack/res caem para 0 → CombatStats "não vence nada".
        let json = r#"{ "name": "A", "level": 1, "hp": 10, "max_hp": 10, "x": 0, "y": 0 }"#;
        let c: Character = serde_json::from_str(json).unwrap();
        let s = c.combat_stats();
        assert_eq!(s.attack, [0, 0, 0, 0]);
        assert_eq!(s.res, [0, 0, 0, 0]);
        assert_eq!(s.hp, 10);
    }

    #[test]
    fn desserializa_fight_data_multi_personagem() {
        // CharacterFightDataSchema: NÃO tem `character` singular — tem `characters`
        // (array, suporte a party) e xp/gold/drops ficam por personagem.
        let json = r#"{
            "cooldown": { "total_seconds": 10, "remaining_seconds": 10, "started_at": "t", "expiration": "t", "reason": "fight" },
            "fight": {
                "result": "win", "turns": 3, "opponent": "chicken", "logs": ["hit"],
                "characters": [ { "character_name": "Aeloria", "xp": 20, "gold": 5, "drops": [ { "code": "feather", "quantity": 2 } ], "final_hp": 80 } ]
            },
            "characters": [ { "name": "Aeloria", "level": 5, "hp": 80, "max_hp": 100, "x": 0, "y": 0 } ]
        }"#;
        let d: FightData = serde_json::from_str(json).unwrap();
        assert_eq!(d.fight.result, "win");
        assert_eq!(d.fight.characters[0].gold, 5);
        assert_eq!(d.characters[0].name, "Aeloria");
    }
}
