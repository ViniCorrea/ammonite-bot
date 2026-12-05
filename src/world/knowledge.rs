use std::collections::HashMap;
use std::sync::Arc;
use crate::world::scenery::Scenery;
use crate::world::models::{Resource, MapTile, Monster, Item, CraftInfo};
use crate::world::combat::estimate_fight;
use crate::models::{CombatStats, Skills, TaskKind};
use crate::world::effects::{effects_of, mob_effects, EffectBook, Status};

// Fração mínima do HP atual que a luta prevista deve deixar de pé. Knob (calibrável).
pub const SAFE_FINAL_HP_FRAC: f64 = 0.15;
// Gate final de luta (spec, resoluções do Builder-check): Monte Carlo SEMEADO de
// FIGHT_MC_SAMPLES lutas; só aceita com P(vitória) ≥ FIGHT_ACCEPT_PROB. O valor esperado
// (estimate_fight + SAFE_FINAL_HP_FRAC) continua como filtro barato ANTES: o Monte Carlo só
// roda no candidato que já passou nele, na ordem de prioridade, até o 1º que passa nos dois.
// Semente fixa → decisão determinística (mesmo estado, mesmo alvo; testável).
pub const FIGHT_ACCEPT_PROB: f64 = 0.95;
pub const FIGHT_MC_SAMPLES: u32 = 200;
pub const FIGHT_MC_SEED: u64 = 0x5EED;

// Régua de combate: Monte Carlo (o caro). Chamar só depois do gate de valor esperado.
// PERF: FIGHT_MC_SAMPLES lutas × ≤100 turnos, sem alocação (~dezenas de µs); roda poucas vezes
// por tick (só nos candidatos que já passaram no valor esperado). CPU entre ações é de graça.
fn likely_win(me: &CombatStats, mob: &Monster) -> bool {
    crate::world::combat::win_probability(me, mob, FIGHT_MC_SAMPLES, FIGHT_MC_SEED) >= FIGHT_ACCEPT_PROB
}

// Pode lutar: os efeitos do monstro são todos confiáveis (ver world::effects) E a régua passa.
pub fn fight_accepted(k: &Knowledge, me: &CombatStats, mob: &Monster) -> bool {
    k.allows(mob) && likely_win(me, mob)
}

/// A régua inteira de uma luta normal SEM olhar o estado dos efeitos — é a da luta de prova.
pub fn meets_bar(me: &CombatStats, mob: &Monster) -> bool {
    ev_safe(me, mob) && likely_win(me, mob)
}

// Gate barato (valor esperado): vitória com hp_final ≥ SAFE_FINAL_HP_FRAC do HP atual.
fn ev_safe(me: &CombatStats, mob: &Monster) -> bool {
    let out = estimate_fight(me, mob);
    out.win && (out.hp_final as f64) >= SAFE_FINAL_HP_FRAC * me.hp as f64
}

// `Knowledge` é o "mundo estático já digerido": em vez de guardar as respostas
// cruas da API e varrer tudo a cada pergunta, pré-computamos índices no
// boot e respondemos consultas em O(1). O par catálogo/tiles se repete por
// domínio (recursos e monstros), mais o índice de bancos:
//
//   resources:      code -> Resource   /  resource_tiles: code -> Vec<(x,y)>
//   monsters:       code -> Monster    /  monster_tiles:  code -> Vec<(x,y)>
//   bank_tiles:     Vec<(x,y)>         (sem catálogo — banco não tem stats)
//
// O `where` do REPL e o GOAP perguntam "onde coleto copper_rocks?" / "onde luto
// chicken?" — isso vira um lookup no HashMap, não uma varredura do mapa inteiro.
pub struct Knowledge {
    resources: HashMap<String, Resource>,
    resource_tiles: HashMap<String, Vec<(i32, i32)>>,
    // item code -> tiles do(s) recurso(s) que o dropam
    resource_by_drop: HashMap<String, Vec<(i32, i32)>>,
    bank_tiles: Vec<(i32, i32)>, // "onde deposito": todos os tiles com content bank
    monster_tiles: HashMap<String, Vec<(i32, i32)>>, // "onde": tiles com content monster
    monsters: HashMap<String, Monster>,              // "stats": catálogo de combate
    items: HashMap<String, Item>,                    // catálogo de itens (receitas de craft)
    workshop_tiles: HashMap<String, Vec<(i32, i32)>>, // "onde": tiles com content workshop, por skill
    task_master_tiles: HashMap<String, Vec<(i32, i32)>>, // tiles tasks_master, por code (monsters|items)
    // Economia (slice 4): tile do Grand Exchange (content `grand_exchange`) e de cada NPC
    // mercador (content `npc`, code = código do NPC). Um tile por NPC: o menor (x, y), para não
    // depender da ordem do mapa. Vêm do mesmo `maps` do cache — sem mudança de schema.
    ge_tile: Option<(i32, i32)>,
    npc_tiles: HashMap<String, (i32, i32)>,
    // Desenho dos tiles, para a UI (compartilhado com a telemetria).
    scenery: Arc<Scenery>,
    // O que já se sabe sobre os efeitos de combate (mutável por dentro).
    effects: EffectBook,
}

impl Knowledge {
    // Consome os Vec por VALOR (move, sem clone): quem chama entrega a posse dos
    // dados desserializados e nós os realojamos nos índices. Depois do build, os
    // Vec originais deixaram de existir — nada foi copiado à toa.
    //
    // PERF: construir o índice UMA vez aqui troca O(n) por consulta (varrer todos
    // os tiles a cada pergunta) por O(1) amortizado (lookup no HashMap). O custo
    // O(n) é pago no boot e amortizado por milhares de consultas — e o bot é
    // I/O-bound pelo cooldown (project_cpu_budget_cooldown), então esse trabalho
    // de CPU no boot é essencialmente de graça.
    pub fn build(resources: Vec<Resource>, maps: Vec<MapTile>, monsters: Vec<Monster>, items: Vec<Item>) -> Knowledge {
        // HashMap `resources` (code → Resource) consumindo o Vec.
        // PERF: `r.code.clone()` — uma cópia de heap do String da chave por recurso.
        // É obrigatória, não desperdício: não dá para escrever `(r.code, r)` porque
        // isso moveria `code` PARA FORA de `r` e depois moveria `r` inteiro na mesma
        // expressão (Rust proíbe usar um valor após mover um campo dele). O clone da
        // chave (pequena) desfaz o conflito. Em C#/Python/JS não há essa regra — uma
        // referência à string e ao objeto coexistem; Rust torna a posse explícita.
        // Custo pago 1x no boot, amortizado a ~zero (bot I/O-bound; ver PERF do build).
        let resources: HashMap<String, Resource> = resources.into_iter().map(|r| (r.code.clone(), r)).collect();
        // PERF: mesmo clone-da-chave do índice de recursos; boot-time, amortiza a ~zero.
        let monsters: HashMap<String, Monster> = monsters.into_iter().map(|m| (m.code.clone(), m)).collect();
        // PERF: mesmo clone-da-chave; catálogo de itens (receitas), boot-time, amortiza a ~zero.
        let items: HashMap<String, Item> = items.into_iter().map(|i| (i.code.clone(), i)).collect();

        // para cada tile cujo `interactions.content`
        //       existe E tem type_ == "resource", empurrar (x,y) em
        //       resource_tiles[content.code]. (o conteúdo é aninhado; ver MapTile)
        // resumindo cara cada codigo de um recurso, temos a coordenada de todos os tiles que o contêm.
        // Também indexamos os tiles de banco (type_ == "bank") no mesmo laço —
        // são dois índices, mas um único passe sobre `maps`.
        let mut resource_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        let mut monster_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        let mut workshop_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        let mut task_master_tiles: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        let mut bank_tiles: Vec<(i32, i32)> = Vec::new();
        let mut ge_tile: Option<(i32, i32)> = None;
        let mut npc_tiles: HashMap<String, (i32, i32)> = HashMap::new();
        let scenery = Arc::new(Scenery::build(&maps));
        for tile in maps {
            if let Some(content) = &tile.interactions.content {
                match content.type_.as_str() {
                    // PERF: content.code.clone() — String own p/ a chave (o `content`
                    // é emprestado; não dá p/ mover um campo p/ fora de um &). Cold
                    // path (boot). Igual ao clone já documentado no índice de recursos.
                    "resource" => { resource_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y)); }
                    // Espelha exatamente o braço "resource" — o `_ => {}` que ignorava
                    // monstros virou este braço ativo. (x,y) i32 Copy; clone só da chave.
                    "monster" => { monster_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y)); }
                    // Banco: só a coordenada importa (não há "code" útil p/ depósito).
                    // (x,y) são i32 Copy → push sem alocação.
                    "bank" => bank_tiles.push((tile.x, tile.y)),
                    // Workshop: espelha "monster"/"resource" — o code é a skill (ex.:
                    // "weaponcrafting"), não um item; um workshop pode processar várias.
                    "workshop" => { workshop_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y)); }
                    // Tasks Master: o code é o TIPO de task que ele emite (monsters|items).
                    "tasks_master" => { task_master_tiles.entry(content.code.clone()).or_default().push((tile.x, tile.y)); }
                    // GE e NPCs: guarda o menor (x, y) — determinístico com vários tiles.
                    "grand_exchange" => {
                        let t = (tile.x, tile.y);
                        ge_tile = Some(ge_tile.map_or(t, |g| g.min(t)));
                    }
                    "npc" => {
                        let t = (tile.x, tile.y);
                        let e = npc_tiles.entry(content.code.clone()).or_insert(t);
                        *e = (*e).min(t);
                    }
                    _ => {} // outros tipos de conteúdo — fora de escopo
                }
            }
        }

        // Índice reverso: item code -> tiles dos recursos que o dropam. Um
        // mesmo item pode ser dropado por mais de um recurso (ex.: dois
        // "veios" diferentes dropando copper_ore) — unimos os tiles de todos.
        // PERF: O(recursos x drops por recurso), boot-time; amortiza a ~zero
        // (bot I/O-bound pelo cooldown). (x,y) é Copy — só copiamos tuplas,
        // não clonamos os Vec de tiles.
        let mut resource_by_drop: HashMap<String, Vec<(i32, i32)>> = HashMap::new();
        for resource in resources.values() {
            if resource.drops.is_empty() { continue; }
            let tiles: &[(i32, i32)] = resource_tiles.get(&resource.code).map_or(&[][..], |v| v.as_slice());
            for drop in &resource.drops {
                resource_by_drop.entry(drop.code.clone()).or_default().extend(tiles.iter().copied());
            }
        }

        Knowledge { resources, resource_tiles, resource_by_drop, bank_tiles, monster_tiles, monsters, items, workshop_tiles, task_master_tiles, ge_tile, npc_tiles, scenery, effects: EffectBook::default() }
    }

    pub fn scenery(&self) -> Arc<Scenery> {
        Arc::clone(&self.scenery)
    }

    // Tile do Grand Exchange, se o mapa conhecido tiver um.
    pub fn ge_tile(&self) -> Option<(i32, i32)> {
        self.ge_tile
    }

    // NPC mercador (código) → tile. Entrada de Market::build.
    pub fn npc_tiles(&self) -> &HashMap<String, (i32, i32)> {
        &self.npc_tiles
    }

    // Devolve &Resource (empréstimo): o dono continua sendo o Knowledge; quem
    // consulta só olha, não leva. Option porque o code pode não existir.
    pub fn resource(&self, code: &str) -> Option<&Resource> {
        self.resources.get(code)
    }

    // Devolve uma FATIA emprestada das coords. &[] quando o code é desconhecido
    // um slice vazio, não um Option, para o chamador iterar sem ramificar.
    pub fn resource_tiles(&self, code: &str) -> &[(i32, i32)] {
        self.resource_tiles.get(code).map_or(&[][..], |v| v.as_slice())
    }

    // Tiles de recursos que DROPAM `item_code` (índice reverso de
    // Resource.drops). Distinto de resource_tiles: aquele é indexado por CODE
    // DE RECURSO (ex.: copper_rocks); este por CODE DE ITEM (ex.: copper_ore)
    // — um recurso "dropa" um item, são namespaces diferentes. Fatia vazia
    // (não Option), mesma convenção de resource_tiles/monster_tiles/workshop_tiles.
    pub fn tiles_for_item_drop(&self, item_code: &str) -> &[(i32, i32)] {
        self.resource_by_drop.get(item_code).map_or(&[][..], |v| v.as_slice())
    }

    // Stats de um monstro conhecido (empréstimo; o dono é o Knowledge). None se desconhecido.
    pub fn monster(&self, code: &str) -> Option<&Monster> {
        self.monsters.get(code)
    }

    // Tiles onde `code` aparece; fatia vazia (não Option) para iterar sem ramificar,
    // espelhando resource_tiles.
    pub fn effects(&self) -> &EffectBook {
        &self.effects
    }

    /// Troca o livro de efeitos (o `main` carrega o do disco).
    pub fn with_effect_book(mut self, effects: EffectBook) -> Self {
        self.effects = effects;
        self
    }

    /// Os efeitos do monstro são todos modelados E confiáveis (sem efeitos: sempre).
    pub fn allows(&self, mob: &Monster) -> bool {
        mob_effects(mob).is_some_and(|fx| effects_of(fx).all(|e| self.effects.status(e) == Status::Trusted))
    }

    pub fn monster_tiles(&self, code: &str) -> &[(i32, i32)] {
        self.monster_tiles.get(code).map_or(&[][..], |v| v.as_slice())
    }

    // Catálogo inteiro de monstros (ordem do HashMap: quem itera desempata por código).
    pub fn monsters(&self) -> impl Iterator<Item = &Monster> {
        self.monsters.values()
    }

    // Receita de um item conhecido, se houver. None se o item não existe no
    // catálogo OU existe mas não é craftável (craft: None, ex.: matéria-prima).
    // Item do catálogo por código (empréstimo; None se desconhecido). Usado pela busca de
    // loadout (brain/loadout.rs) para ler type/effects/conditions.
    pub fn item(&self, code: &str) -> Option<&Item> {
        self.items.get(code)
    }

    // Catálogo inteiro de itens, em ordem ARBITRÁRIA (HashMap) — quem precisa de ordem
    // determinística ordena (ver brain/loadout.rs::best_gear_goal).
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.values()
    }

    // Catálogo inteiro de recursos, em ordem ARBITRÁRIA (HashMap) — espelha `items()`; quem
    // precisa de ordem determinística desempata por código (ver brain/training.rs).
    pub fn resources(&self) -> impl Iterator<Item = &Resource> {
        self.resources.values()
    }

    pub fn recipe(&self, code: &str) -> Option<&CraftInfo> {
        self.items.get(code).and_then(|i| i.craft.as_ref())
    }

    // Tiles de workshop da skill dada. Fatia vazia (não Option) — mesma
    // convenção de resource_tiles/monster_tiles.
    pub fn workshop_tiles(&self, skill: &str) -> &[(i32, i32)] {
        self.workshop_tiles.get(skill).map_or(&[][..], |v| v.as_slice())
    }

    // Banco mais perto de `pos` (Manhattan). Option porque o mundo pode não ter
    // banco conhecido (mapa incompleto) — o chamador (Deposit) decide o que fazer.
    // PERF: varre todos os bancos (tipicamente poucos) computando |dx|+|dy|. O(bancos)
    // por chamada; cold path por tick, irrelevante. min_by_key com a distância como
    // chave — em C# seria banks.MinBy(dist); em Python min(banks, key=dist); em JS
    // um reduce comparando. i64 na soma p/ não estourar i32 em coords extremas.
    pub fn nearest_bank(&self, pos: (i32, i32)) -> Option<(i32, i32)> {
        self.bank_tiles
            .iter()
            .copied()
            .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
    }

    // Melhor recurso coletável AGORA: maior `level` entre os que exigem `level <= cap`;
    // empate de tier → tile mais perto de `pos`. Devolve (code, melhor_tile) já
    // resolvido, ou None se nada é alcançável no nível atual / não tem tile.
    //
    // Proxy assumido (v1): usamos o `level` único do personagem como se fosse o nível
    // de TODA skill (não modelamos mining/woodcutting separados ainda) — ver spec.
    //
    // PERF: O(recursos) para achar o maior tier + O(tiles do escolhido) p/ o mais
    // perto. Cold path por tick; clareza > micro-opt. Aloca 1 String (o code do
    // vencedor) — inevitável, o retorno é owned. Em C#/LINQ seria um GroupBy/OrderBy;
    // aqui fazemos à mão p/ ficar explícito.
    pub fn best_gatherable(&self, cap: i32, pos: (i32, i32)) -> Option<(String, (i32, i32))> {
        let dist = |t: &(i32, i32)| (t.0 - pos.0).unsigned_abs() as i64 + (t.1 - pos.1).unsigned_abs() as i64;
        self.resources
            .values()
            .filter(|r| r.level <= cap)                      // alcançável
            .filter_map(|r| {
                // nearest tile deste recurso (pula recursos sem tile conhecido)
                let tile = self.resource_tiles(&r.code).iter().copied().min_by_key(|t| dist(t))?;
                Some((r.level, tile, r.code.clone()))
            })
            // maior tier vence; empate → menor distância do tile escolhido
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| dist(&b.1).cmp(&dist(&a.1))))
            .map(|(_lvl, tile, code)| (code, tile))
    }

    // Melhor monstro vencível AGORA: maior `level` entre os que o estimador prevê
    // vitória; empate → tile mais perto de `pos`. Espelha best_gatherable, mas o
    // filtro `level <= cap` cru é substituído pelo gate `estimate_fight(..).win`.
    //
    // PERF: O(monstros conhecidos) chamadas ao estimador (cada uma O(1)) + O(tiles do
    // escolhido) p/ o mais perto. Cold path por tick; cooldown domina. Aloca 1 String
    // (o code do vencedor) — inevitável, retorno owned.
    // Onde coletar `item` com as skills atuais: recurso que o dropa, com `level <= skill do
    // recurso` e tile conhecido; o tile mais próximo de `pos`. Devolve (code do RECURSO, tile).
    // Namespaces: `item` é código de ITEM; o retorno é código de RECURSO (ver tiles_for_item_drop).
    // PERF: O(recursos × drops) por chamada, cold path por tick (ADR-0004).
    pub fn raw_source(&self, item: &str, skills: &Skills, pos: (i32, i32)) -> Option<(String, (i32, i32))> {
        let dist = |t: &(i32, i32)| (t.0 - pos.0).unsigned_abs() as i64 + (t.1 - pos.1).unsigned_abs() as i64;
        self.resources.values()
            .filter(|r| r.drops.iter().any(|d| d.code == item) && r.level <= skills.level(&r.skill))
            .filter_map(|r| {
                let tile = self.resource_tiles(&r.code).iter().copied().min_by_key(|t| dist(t))?;
                Some((dist(&tile), tile, r.code.clone()))
            })
            .min_by_key(|(d, _, _)| *d)
            .map(|(_, tile, code)| (code, tile))
    }

    // Recurso MAIS EFICIENTE para coletar `item` com as skills atuais (independe da posição):
    // menor custo esperado em coletas por unidade = rate / quantidade média por drop. `rate` é
    // o denominador "1 em N" da API (verificado: copper_rocks → copper_ore rate 1, gemas 200,
    // diamante 1500). Empate → código do recurso. Só recursos com tile conhecido.
    // Devolve (código do RECURSO, coletas por unidade).
    // PERF: O(recursos × drops) por chamada; cold path (ADR-0004).
    pub fn best_drop_source(&self, item: &str, skills: &Skills) -> Option<(&str, f64)> {
        self.resources.values()
            .filter(|r| r.level <= skills.level(&r.skill) && !self.resource_tiles(&r.code).is_empty())
            .filter_map(|r| {
                let d = r.drops.iter().find(|d| d.code == item)?;
                let avg = ((d.min_quantity + d.max_quantity) as f64 / 2.0).max(1.0);
                Some((r.code.as_str(), d.rate.max(1) as f64 / avg))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)))
    }

    // Recurso de MENOR nível que dropa `item` (com tile conhecido), IGNORANDO a skill atual —
    // diz "qual nível de coleta destrava este item". Empate → código. Independe da posição.
    // None = nenhum recurso com tile dropa o item (não há fonte em nível algum).
    // PERF: O(recursos × drops) por chamada; só roda quando best_drop_source falhou (cold path).
    pub fn lowest_level_source(&self, item: &str) -> Option<&Resource> {
        self.resources.values()
            .filter(|r| r.drops.iter().any(|d| d.code == item) && !self.resource_tiles(&r.code).is_empty())
            .min_by(|a, b| a.level.cmp(&b.level).then_with(|| a.code.cmp(&b.code)))
    }

    // Viabilidade de uma task de ITEM: matéria-prima coletável, OU 1 craft cujos ingredientes são
    // todos matéria-prima coletável (cadeia de 1 nível) com skill e workshop conhecidos.
    // Item desconhecido/sem fonte/cadeia funda/skill baixa → false (inviável, nunca panica).
    pub fn item_task_feasible(&self, item: &str, skills: &Skills) -> bool {
        match self.recipe(item) {
            None => self.raw_source(item, skills, (0, 0)).is_some(),
            Some(r) => r.level <= skills.level(&r.skill)
                && !self.workshop_tiles(&r.skill).is_empty()
                && r.items.iter().all(|ing| self.recipe(&ing.code).is_none()
                    && self.raw_source(&ing.code, skills, (0, 0)).is_some()),
        }
    }

    // Mestre de tasks mais próximo (Manhattan) do `kind` pedido.
    pub fn task_master_tile(&self, kind: TaskKind, pos: (i32, i32)) -> Option<(i32, i32)> {
        self.task_master_tiles.get(kind.as_str())?
            .iter().copied()
            .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
    }

    // Alvo de luta: o monstro da task (se dado, conhecido e vencível com margem), senão o
    // melhor vencível geral. Nunca força um monstro que o estimador não vence.
    // PERF: no máx. 2 estimativas O(1) + 1 varredura dos monstros; desprezível (ADR-0004).
    pub fn fight_target(&self, me: &CombatStats, task_monster: Option<&str>, pos: (i32, i32)) -> Option<(String, (i32, i32))> {
        self.fight_target_excluding(me, task_monster, pos, &|_| false)
    }

    // Como `fight_target`, mas ignora monstros para os quais `banned(code)` é true (lutas
    // perdidas com o equipamento atual: o simulador errou, não repetir).
    pub fn fight_target_excluding(&self, me: &CombatStats, task_monster: Option<&str>, pos: (i32, i32), banned: &dyn Fn(&str) -> bool) -> Option<(String, (i32, i32))> {
        if let Some(code) = task_monster.filter(|c| !banned(c)) {
            if let Some(mob) = self.monsters.get(code) {
                // `&&` curto-circuita: o Monte Carlo só roda se o valor esperado já passou.
                if ev_safe(me, mob) && fight_accepted(self, me, mob) {
                    let tile = self.monster_tiles(code).iter().copied()
                        .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64);
                    if let Some(tile) = tile { return Some((code.to_string(), tile)); }
                }
            }
        }
        self.best_fightable_excluding(me, pos, banned)
    }

    // Monstros com stats E tile conhecidos, na ordem de preferência de alvo: maior nível
    // primeiro, empate → tile mais perto de `pos`, empate → code (determinístico; o HashMap
    // não tem ordem). Devolve (monstro, tile mais próximo). Usado pela escolha de alvo com o
    // gear POTENCIAL (brain/loadout.rs::potential_target), que para no 1º vencível.
    // PERF: O(monstros) + sort O(m log m) e 1 Vec por chamada; m ~ dezenas, cold path por tick.
    pub fn monsters_by_priority(&self, pos: (i32, i32)) -> Vec<(&Monster, (i32, i32))> {
        let dist = |t: &(i32, i32)| (t.0 - pos.0).unsigned_abs() as i64 + (t.1 - pos.1).unsigned_abs() as i64;
        let mut out: Vec<(&Monster, (i32, i32))> = self.monster_tiles.iter()
            .filter_map(|(code, tiles)| {
                let mob = self.monsters.get(code)?;
                let tile = tiles.iter().copied().min_by_key(|t| dist(t))?;
                Some((mob, tile))
            })
            .collect();
        out.sort_by(|a, b| b.0.level.cmp(&a.0.level)
            .then_with(|| dist(&a.1).cmp(&dist(&b.1)))
            .then_with(|| a.0.code.cmp(&b.0.code)));
        out
    }

    // Tile mais próximo de um monstro conhecido (None se sem tile).
    pub fn nearest_monster_tile(&self, code: &str, pos: (i32, i32)) -> Option<(i32, i32)> {
        self.monster_tiles(code).iter().copied()
            .min_by_key(|&(x, y)| (x - pos.0).unsigned_abs() as i64 + (y - pos.1).unsigned_abs() as i64)
    }

    pub fn best_fightable(&self, me: &CombatStats, pos: (i32, i32)) -> Option<(String, (i32, i32))> {
        self.best_fightable_excluding(me, pos, &|_| false)
    }

    // Ordem de preferência = monsters_by_priority (maior nível, tile mais perto, code). Os
    // gates: valor esperado (barato) em todos; Monte Carlo + efeitos (fight_accepted) só nos
    // que passaram, na ordem, parando no 1º aceito.
    // PERF: monsters_by_priority aloca 1 Vec + sort por chamada (m ~ dezenas); o Monte Carlo
    // roda no máximo até o 1º aceito — no caso comum, 1 vez.
    pub fn best_fightable_excluding(&self, me: &CombatStats, pos: (i32, i32), banned: &dyn Fn(&str) -> bool) -> Option<(String, (i32, i32))> {
        self.monsters_by_priority(pos).into_iter()
            .filter(|(mob, _)| !banned(&mob.code))
            // Gate de vitória + margem de segurança: sobreviver "por pouco" não basta.
            // Medido ao vivo: chicken custa ~47% do HP máx por luta; começando a 50%
            // o personagem terminava a ~10%. Exigimos hp_final >= SAFE_FINAL_HP_FRAC do HP atual.
            .filter(|(mob, _)| ev_safe(me, mob))
            .find(|(mob, _)| fight_accepted(self, me, mob))
            .map(|(mob, tile)| (mob.code.clone(), tile))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::models::{Resource, MapTile, MapInteractions, MapContent, DropRate};

    fn res(code: &str) -> Resource { Resource { code: code.to_string(), skill: "mining".to_string(), level: 1, drops: vec![] } }
    fn tile(x: i32, y: i32, code: Option<&str>) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: code.map(|c| MapContent { type_: "resource".to_string(), code: c.to_string() }),
        }, ..Default::default() }
    }

    #[test]
    fn resource_tiles_returns_all_matching_coords() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![tile(2, 0, Some("copper_rocks")), tile(3, 1, Some("copper_rocks")), tile(9, 9, None)],
            vec![],
            vec![],
        );
        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0), (3, 1)]);
    }

    #[test]
    fn resource_tiles_empty_for_unknown_code() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert_eq!(k.resource_tiles("nope"), &[] as &[(i32, i32)]);
    }

    #[test]
    fn resource_looks_up_definition() {
        let k = Knowledge::build(vec![res("iron_rocks")], vec![], vec![], vec![]);
        assert_eq!(k.resource("iron_rocks").unwrap().skill, "mining");
        assert!(k.resource("nope").is_none());
    }

    #[test]
    fn non_resource_content_is_ignored_in_index() {
        // um tile de monstro com o mesmo code não deve entrar no índice de recursos
        let mut t = tile(1, 1, Some("copper_rocks"));
        if let Some(c) = t.interactions.content.as_mut() { c.type_ = "monster".to_string(); }
        let k = Knowledge::build(vec![res("copper_rocks")], vec![t], vec![], vec![]);
        assert_eq!(k.resource_tiles("copper_rocks"), &[] as &[(i32, i32)]);
    }

    fn bank_tile(x: i32, y: i32) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "bank".to_string(), code: "bank".to_string() }),
        }, ..Default::default() }
    }
    fn res_lvl(code: &str, level: i32) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level, drops: vec![] }
    }

    #[test]
    fn nearest_bank_picks_closest_by_manhattan() {
        let k = Knowledge::build(vec![], vec![bank_tile(4, 4), bank_tile(1, 0)], vec![], vec![]);
        assert_eq!(k.nearest_bank((0, 0)), Some((1, 0))); // dist 1 vs 8
    }

    #[test]
    fn nearest_bank_none_when_no_bank() {
        let k = Knowledge::build(vec![res_lvl("copper_rocks", 1)], vec![], vec![], vec![]);
        assert_eq!(k.nearest_bank((0, 0)), None);
    }

    #[test]
    fn best_gatherable_picks_highest_tier_within_level() {
        // level 5 char: iron(1) e coal(5) são alcançáveis, mithril(20) não.
        let k = Knowledge::build(
            vec![res_lvl("iron_rocks", 1), res_lvl("coal_rocks", 5), res_lvl("mithril_rocks", 20)],
            vec![
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "iron_rocks".to_string() }) }, ..Default::default() },
                MapTile { x: 9, y: 9, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "coal_rocks".to_string() }) }, ..Default::default() },
                MapTile { x: 1, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "mithril_rocks".to_string() }) }, ..Default::default() },
            ],
            vec![],
            vec![],
        );
        let (code, tile) = k.best_gatherable(5, (0, 0)).unwrap();
        assert_eq!(code, "coal_rocks"); // maior level <= 5
        assert_eq!(tile, (9, 9));       // seu único tile
    }

    #[test]
    fn best_gatherable_breaks_tier_ties_by_nearest_tile() {
        // Dois recursos nível 1; a partir de (0,0) o tile mais perto vence.
        let k = Knowledge::build(
            vec![res_lvl("copper_rocks", 1), res_lvl("ash_tree", 1)],
            vec![
                MapTile { x: 6, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "copper_rocks".to_string() }) }, ..Default::default() },
                MapTile { x: 2, y: 0, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "ash_tree".to_string() }) }, ..Default::default() },
            ],
            vec![],
            vec![],
        );
        let (code, tile) = k.best_gatherable(1, (0, 0)).unwrap();
        assert_eq!(code, "ash_tree");
        assert_eq!(tile, (2, 0));
    }

    #[test]
    fn best_gatherable_none_when_nothing_within_level() {
        let k = Knowledge::build(
            vec![res_lvl("mithril_rocks", 20)],
            vec![MapTile { x: 1, y: 1, interactions: MapInteractions { content: Some(MapContent { type_: "resource".to_string(), code: "mithril_rocks".to_string() }) }, ..Default::default() }],
            vec![],
            vec![],
        );
        assert_eq!(k.best_gatherable(5, (0, 0)), None);
    }

    fn mon(code: &str, level: i32, hp: i32) -> crate::world::models::Monster {
        crate::world::models::Monster { critical_strike: 0, initiative: 0, effects: vec![], 
            code: code.to_string(), name: code.to_string(), level, hp,
            attack_fire: 0, attack_earth: 0, attack_water: 0, attack_air: 0,
            res_fire: 0, res_earth: 0, res_water: 0, res_air: 0,
            min_gold: 0, max_gold: 0, drops: vec![],
        }
    }
    fn monster_tile(x: i32, y: i32, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "monster".to_string(), code: code.to_string() }),
        }, ..Default::default() }
    }

    #[test]
    fn indexes_monster_tiles_without_polluting_resource_tiles() {
        let k = Knowledge::build(
            vec![res("copper_rocks")],
            vec![tile(2, 0, Some("copper_rocks")), monster_tile(4, 4, "chicken"), monster_tile(5, 5, "chicken")],
            vec![mon("chicken", 1, 60)],
            vec![],
        );
        assert_eq!(k.monster_tiles("chicken"), &[(4, 4), (5, 5)]);
        assert_eq!(k.resource_tiles("copper_rocks"), &[(2, 0)]); // recurso intacto
        assert_eq!(k.monster("chicken").unwrap().hp, 60);
        assert!(k.monster("nope").is_none());
        assert_eq!(k.monster_tiles("nope"), &[] as &[(i32, i32)]);
    }

    fn fighter() -> crate::models::CombatStats {
        // 50 de fogo, 100 HP, sem resistência: vence qualquer monstro fraco dos testes.
        crate::models::CombatStats { attack: [50, 0, 0, 0], res: [0; 4], hp: 100, ..Default::default() }
    }

    #[test]
    fn best_fightable_picks_highest_level_winnable() {
        let k = Knowledge::build(
            vec![],
            vec![monster_tile(2, 0, "chicken"), monster_tile(9, 9, "wolf")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 60)], // ambos venciveis por fighter()
            vec![],
        );
        let (code, tile) = k.best_fightable(&fighter(), (0, 0)).unwrap();
        assert_eq!(code, "wolf"); // maior level entre os venciveis
        assert_eq!(tile, (9, 9));
    }

    #[test]
    fn best_fightable_ignores_unwinnable_even_if_closer() {
        // "tank" tem 100% de resistência a fogo → dano_meu=0 → invencível para fighter(),
        // mesmo estando mais perto. "chicken" (longe, vencível) deve ser escolhido.
        let mut tank = mon("tank", 9, 40);
        tank.res_fire = 100;
        let k = Knowledge::build(
            vec![],
            vec![monster_tile(1, 0, "tank"), monster_tile(8, 0, "chicken")],
            vec![tank, mon("chicken", 1, 30)],
            vec![],
        );
        let (code, _) = k.best_fightable(&fighter(), (0, 0)).unwrap();
        assert_eq!(code, "chicken");
    }

    #[test]
    fn best_fightable_rejects_win_that_leaves_too_little_hp() {
        // Caso real: eu 120 HP, 4 de dano; mob 60 HP, 4 de dano → vence, mas termina com 64.
        // Com só 60 HP no início a mesma luta termina a 4 (<30% de 60) → recusar.
        let mut chicken = mon("chicken", 1, 60);
        chicken.attack_water = 4;
        let k = Knowledge::build(vec![], vec![monster_tile(0, 1, "chicken")], vec![chicken], vec![]);
        let me = |hp| crate::models::CombatStats { attack: [0, 4, 0, 0], res: [0; 4], hp, ..Default::default() };
        assert!(k.best_fightable(&me(120), (0, 0)).is_some());
        assert_eq!(k.best_fightable(&me(60), (0, 0)), None);
    }

    #[test]
    fn monsters_by_priority_orders_by_level_then_distance() {
        let k = Knowledge::build(vec![],
            vec![monster_tile(9, 9, "wolf"), monster_tile(6, 0, "chicken"), monster_tile(2, 0, "duck"), monster_tile(1, 1, "ghost")],
            vec![mon("wolf", 5, 60), mon("chicken", 1, 30), mon("duck", 1, 30)], vec![]); // ghost sem stats
        let order: Vec<&str> = k.monsters_by_priority((0, 0)).iter().map(|(m, _)| m.code.as_str()).collect();
        assert_eq!(order, vec!["wolf", "duck", "chicken"]);
        assert_eq!(k.nearest_monster_tile("chicken", (0, 0)), Some((6, 0)));
        assert_eq!(k.nearest_monster_tile("nope", (0, 0)), None);
    }

    fn node(code: &str, skill: &str, level: i32, drop: &str) -> Resource {
        Resource { code: code.into(), skill: skill.into(), level,
            drops: vec![DropRate { code: drop.into(), rate: 1, min_quantity: 1, max_quantity: 1 }] }
    }
    fn recipe_item(code: &str, skill: &str, level: i32, ings: &[(&str, i32)]) -> crate::world::models::Item {
        crate::world::models::Item { conditions: vec![], 
            effects: vec![], code: code.into(), name: code.into(), level, type_: "resource".into(), subtype: String::new(),
            craft: Some(CraftInfo { skill: skill.into(), level, quantity: 1,
                items: ings.iter().map(|(c, q)| crate::world::models::RecipeItem { code: c.to_string(), quantity: *q }).collect() }),
        }
    }
    fn feas_world() -> Knowledge {
        Knowledge::build(
            vec![node("copper_rocks", "mining", 1, "copper_ore"), node("iron_rocks", "mining", 10, "iron_ore"), node("sunflower_field", "alchemy", 1, "sunflower")],
            vec![tile(2, 0, Some("copper_rocks")), tile(5, 5, Some("iron_rocks")), tile(1, 1, Some("sunflower_field")),
                 MapTile { x: 7, y: 7, interactions: MapInteractions { content: Some(MapContent { type_: "workshop".into(), code: "mining".into() }) }, ..Default::default() }],
            vec![],
            vec![recipe_item("copper_bar", "mining", 1, &[("copper_ore", 10)]),
                 recipe_item("iron_bar", "mining", 10, &[("iron_ore", 10)]),
                 recipe_item("potion", "alchemy", 5, &[("sunflower", 3)]),
                 recipe_item("deep", "mining", 1, &[("copper_bar", 1)])],
        )
    }
    fn sk(mining: i32, alchemy: i32) -> Skills { Skills { mining, alchemy, ..Default::default() } }

    #[test]
    fn raw_source_respects_skill_and_picks_nearest() {
        let k = feas_world();
        assert_eq!(k.raw_source("copper_ore", &sk(1, 1), (0, 0)), Some(("copper_rocks".to_string(), (2, 0))));
        assert_eq!(k.raw_source("iron_ore", &sk(1, 1), (0, 0)), None); // exige mining 10
        assert_eq!(k.raw_source("iron_ore", &sk(10, 1), (0, 0)).unwrap().0, "iron_rocks");
        assert_eq!(k.raw_source("nope", &sk(50, 50), (0, 0)), None);
    }

    #[test]
    fn item_task_feasibility_cases() {
        let k = feas_world();
        assert!(k.item_task_feasible("copper_ore", &sk(1, 1)));      // raw
        assert!(k.item_task_feasible("copper_bar", &sk(1, 1)));      // 1 craft sobre raw
        assert!(!k.item_task_feasible("iron_bar", &sk(1, 1)));       // skill do craft baixa
        assert!(!k.item_task_feasible("potion", &sk(1, 1)));         // alchemy 5 > 1
        assert!(!k.item_task_feasible("deep", &sk(50, 50)));         // ingrediente também é craftado (2 níveis)
        assert!(!k.item_task_feasible("unknown_item", &sk(50, 50))); // desconhecido = inviável
    }

    #[test]
    fn craft_without_known_workshop_is_infeasible() {
        let k = Knowledge::build(vec![node("copper_rocks", "mining", 1, "copper_ore")], vec![tile(2, 0, Some("copper_rocks"))], vec![],
            vec![recipe_item("copper_bar", "mining", 1, &[("copper_ore", 10)])]);
        assert!(!k.item_task_feasible("copper_bar", &sk(1, 1)));
    }

    fn master_tile(x: i32, y: i32, code: &str) -> MapTile {
        MapTile { x, y, interactions: MapInteractions {
            content: Some(MapContent { type_: "tasks_master".to_string(), code: code.to_string() }),
        }, ..Default::default() }
    }

    #[test]
    fn task_master_tile_picks_nearest_of_kind() {
        let k = Knowledge::build(vec![],
            vec![master_tile(1, 2, "monsters"), master_tile(4, 13, "items"), master_tile(9, 9, "monsters")],
            vec![], vec![]);
        assert_eq!(k.task_master_tile(TaskKind::Monsters, (0, 0)), Some((1, 2)));
        assert_eq!(k.task_master_tile(TaskKind::Items, (0, 0)), Some((4, 13)));
        assert_eq!(k.task_master_tile(TaskKind::Monsters, (9, 8)), Some((9, 9)));
    }

    // Margem de 15% (decisão do operador, 2026-12-04): mato em 2 golpes e apanho 1.
    #[test]
    fn a_win_leaving_a_fifth_of_hp_is_accepted_and_a_tenth_is_not() {
        let me = crate::models::CombatStats { attack: [10, 0, 0, 0], hp: 100, max_hp: 100, ..Default::default() };
        let fight = |hit: i32| {
            let mut m = mon("brute", 1, 20);
            m.attack_fire = hit;
            let k = Knowledge::build(vec![], vec![monster_tile(1, 0, "brute")], vec![m], vec![]);
            k.best_fightable(&me, (0, 0)).is_some()
        };
        assert!(fight(80), "sobram 20%");
        assert!(!fight(90), "sobram 10%");
    }

    #[test]
    fn task_master_tile_none_when_unknown() {
        let k = Knowledge::build(vec![], vec![master_tile(1, 2, "monsters")], vec![], vec![]);
        assert_eq!(k.task_master_tile(TaskKind::Items, (0, 0)), None);
    }

    #[test]
    fn fight_target_prefers_winnable_task_monster_over_best() {
        let k = Knowledge::build(vec![],
            vec![monster_tile(1, 0, "chicken"), monster_tile(9, 9, "wolf")],
            vec![mon("chicken", 1, 30), mon("wolf", 5, 60)], vec![]);
        // sem task: o de maior nível (wolf); com task chicken vencível: chicken.
        assert_eq!(k.fight_target(&fighter(), None, (0, 0)).unwrap().0, "wolf");
        assert_eq!(k.fight_target(&fighter(), Some("chicken"), (0, 0)).unwrap(), ("chicken".to_string(), (1, 0)));
    }

    #[test]
    fn fight_target_ignores_unwinnable_task_monster() {
        let mut tank = mon("tank", 9, 40);
        tank.res_fire = 100; // dano_meu = 0 → invencível
        let k = Knowledge::build(vec![],
            vec![monster_tile(1, 0, "tank"), monster_tile(8, 0, "chicken")],
            vec![tank, mon("chicken", 1, 30)], vec![]);
        assert_eq!(k.fight_target(&fighter(), Some("tank"), (0, 0)).unwrap().0, "chicken");
    }

    #[test]
    fn best_fightable_none_when_nothing_winnable() {
        let weak = crate::models::CombatStats::default(); // não vence nada
        let k = Knowledge::build(vec![], vec![monster_tile(1, 0, "chicken")], vec![mon("chicken", 1, 30)], vec![]);
        assert_eq!(k.best_fightable(&weak, (0, 0)), None);
    }

    #[test]
    fn a_monster_with_an_effect_is_a_target_only_once_the_effect_is_trusted() {
        use crate::world::effects::{CombatEffect, Status};
        let mut venomous = mon("venomous", 3, 30);
        venomous.effects = vec![crate::world::models::Effect { code: "poison".into(), value: 1 }];
        let k = Knowledge::build(vec![], vec![monster_tile(1, 0, "venomous")], vec![venomous.clone()], vec![]);
        let strong = crate::models::CombatStats { attack: [50, 0, 0, 0], hp: 500, max_hp: 500, ..Default::default() };
        assert!(!k.allows(&venomous));
        assert_eq!(k.best_fightable(&strong, (0, 0)), None);
        for status in [Status::Refused, Status::Unproven] {
            k.effects().set(CombatEffect::Poison, status);
            assert_eq!(k.best_fightable(&strong, (0, 0)), None, "{status:?}");
        }
        k.effects().set(CombatEffect::Poison, Status::Trusted);
        assert!(k.allows(&venomous));
        assert_eq!(k.best_fightable(&strong, (0, 0)), Some(("venomous".to_string(), (1, 0))));
        // Efeito que o simulador não modela continua fora, mesmo com os outros confiáveis.
        venomous.effects.push(crate::world::models::Effect { code: "burn".into(), value: 1 });
        assert!(!k.allows(&venomous));
    }

    // "brute" (nv 5): pelo valor esperado é vitória segura, mas sem crítico eu preciso de 3
    // golpes e ele me mata no 2º dele. Eu: 40 fogo, 50% crítico (esperado 50/golpe), 100 HP.
    // Ele: 100 HP, 50 fogo. EV: mato em 2, apanho 1 → hp_final 50 (≥ 30%). Real: só mato em 2
    // com ≥ 1 crítico nos 2 golpes (P = 0.75) → P(vitória) ≈ 0.75 < FIGHT_ACCEPT_PROB.
    fn gambler() -> crate::models::CombatStats {
        crate::models::CombatStats { attack: [40, 0, 0, 0], crit: 50, hp: 100, max_hp: 100, ..Default::default() }
    }
    fn brute() -> crate::world::models::Monster {
        let mut b = mon("brute", 5, 100);
        b.attack_fire = 50;
        b
    }

    #[test]
    fn monte_carlo_gate_rejects_expected_value_win_with_low_probability() {
        let me = gambler();
        let out = estimate_fight(&me, &brute());
        assert!(out.win && out.hp_final as f64 >= SAFE_FINAL_HP_FRAC * me.hp as f64, "pré-condição: EV diz vitória segura");
        let p = crate::world::combat::win_probability(&me, &brute(), FIGHT_MC_SAMPLES, FIGHT_MC_SEED);
        assert!(p < FIGHT_ACCEPT_PROB, "pré-condição: P = {p}");
        assert!(!k_fight_accepts(&me, &brute()));
        let k = Knowledge::build(vec![],
            vec![monster_tile(1, 0, "brute"), monster_tile(8, 0, "chicken")],
            vec![brute(), mon("chicken", 1, 30)], vec![]);
        // Seleção cai para o próximo na prioridade que passa nos DOIS gates.
        assert_eq!(k.best_fightable(&me, (0, 0)).unwrap().0, "chicken");
        assert_eq!(k.fight_target(&me, Some("brute"), (0, 0)).unwrap().0, "chicken");
    }

    fn k_fight_accepts(me: &crate::models::CombatStats, mob: &crate::world::models::Monster) -> bool {
        fight_accepted(&Knowledge::build(vec![], vec![], vec![], vec![]), me, mob)
    }

    #[test]
    fn monster_with_effects_is_not_targeted() {
        // Efeitos (lifesteal, burn, poison...) não são simulados: monstro com efeito fica fora
        // da escolha mesmo sendo uma vitória fácil para o estimador.
        let mut vamp = mon("vampire", 5, 30);
        vamp.effects = vec![crate::world::models::Effect { code: "lifesteal".into(), value: 10 }];
        let k = Knowledge::build(vec![],
            vec![monster_tile(1, 0, "vampire"), monster_tile(8, 0, "chicken")],
            vec![vamp, mon("chicken", 1, 30)], vec![]);
        assert_eq!(k.best_fightable(&fighter(), (0, 0)).unwrap().0, "chicken");
        assert_eq!(k.fight_target(&fighter(), Some("vampire"), (0, 0)).unwrap().0, "chicken");
        assert!(!k.monsters_by_priority((0, 0)).is_empty());
    }

    #[test]
    fn best_fightable_breaks_level_ties_by_nearest_tile() {
        let k = Knowledge::build(
            vec![],
            vec![monster_tile(6, 0, "chicken"), monster_tile(2, 0, "duck")],
            vec![mon("chicken", 1, 30), mon("duck", 1, 30)], // mesmo level
            vec![],
        );
        let (code, tile) = k.best_fightable(&fighter(), (0, 0)).unwrap();
        assert_eq!(code, "duck"); // tile mais perto
        assert_eq!(tile, (2, 0));
    }

    #[test]
    fn workshop_tiles_returns_matching_coords() {
        let workshop_tile = MapTile { x: 6, y: 6, interactions: MapInteractions {
            content: Some(MapContent { type_: "workshop".to_string(), code: "weaponcrafting".to_string() }),
        }, ..Default::default() };
        let k = Knowledge::build(vec![], vec![workshop_tile], vec![], vec![]);
        assert_eq!(k.workshop_tiles("weaponcrafting"), &[(6, 6)]);
        assert_eq!(k.workshop_tiles("nope"), &[] as &[(i32, i32)]);
    }

    fn item_with_recipe() -> crate::world::models::Item {
        crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_dagger".to_string(), name: "Copper Dagger".to_string(), level: 1,
            type_: "weapon".to_string(), subtype: "dagger".to_string(),
            craft: Some(crate::world::models::CraftInfo {
                skill: "weaponcrafting".to_string(), level: 1,
                items: vec![crate::world::models::RecipeItem { code: "copper_bar".to_string(), quantity: 6 }],
                quantity: 1,
            }),
        }
    }

    #[test]
    fn recipe_looks_up_craft_info_from_item_catalog() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![item_with_recipe()]);
        let recipe = k.recipe("copper_dagger").unwrap();
        assert_eq!(recipe.skill, "weaponcrafting");
        assert_eq!(recipe.items[0].code, "copper_bar");
        assert_eq!(recipe.items[0].quantity, 6);
    }

    #[test]
    fn recipe_none_for_item_without_craft_or_unknown_code() {
        let item = crate::world::models::Item { conditions: vec![],  effects: vec![],
            code: "copper_ore".to_string(), name: "Copper Ore".to_string(), level: 1,
            type_: "resource".to_string(), subtype: "mining".to_string(), craft: None,
        };
        let k = Knowledge::build(vec![], vec![], vec![], vec![item]);
        assert!(k.recipe("copper_ore").is_none());
        assert!(k.recipe("nope").is_none());
    }

    fn res_with_drop(code: &str, drop_code: &str) -> Resource {
        Resource { code: code.to_string(), skill: "mining".to_string(), level: 1,
            drops: vec![DropRate { code: drop_code.to_string(), rate: 1, min_quantity: 1, max_quantity: 1 }] }
    }

    #[test]
    fn tiles_for_item_drop_returns_tiles_of_resource_that_drops_it() {
        let k = Knowledge::build(
            vec![res_with_drop("copper_rocks", "copper_ore")],
            vec![tile(2, 0, Some("copper_rocks")), tile(3, 1, Some("copper_rocks"))],
            vec![], vec![],
        );
        assert_eq!(k.tiles_for_item_drop("copper_ore"), &[(2, 0), (3, 1)]);
    }

    #[test]
    fn tiles_for_item_drop_empty_for_unknown_item() {
        let k = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert_eq!(k.tiles_for_item_drop("nope"), &[] as &[(i32, i32)]);
    }

    #[test]
    fn tiles_for_item_drop_unions_tiles_from_multiple_resources_dropping_same_item() {
        let k = Knowledge::build(
            vec![res_with_drop("copper_rocks", "copper_ore"), res_with_drop("copper_vein", "copper_ore")],
            vec![tile(2, 0, Some("copper_rocks")), tile(9, 9, Some("copper_vein"))],
            vec![], vec![],
        );
        let mut got = k.tiles_for_item_drop("copper_ore").to_vec();
        got.sort();
        assert_eq!(got, vec![(2, 0), (9, 9)]);
    }

    #[test]
    fn tiles_for_item_drop_distinct_from_resource_tiles_for_same_code() {
        // "copper_ore" nunca é code de recurso nos dados reais — só de item.
        // Prova que os dois índices não se confundem quando o code é o mesmo
        // valor usado em papéis diferentes.
        let k = Knowledge::build(
            vec![res_with_drop("copper_rocks", "copper_ore")],
            vec![tile(2, 0, Some("copper_rocks"))],
            vec![], vec![],
        );
        assert_eq!(k.resource_tiles("copper_ore"), &[] as &[(i32, i32)]);
        assert_eq!(k.tiles_for_item_drop("copper_ore"), &[(2, 0)]);
    }

    #[test]
    fn lowest_level_source_picks_lowest_level_with_tile_ties_by_code() {
        let r = |code: &str, level: i32| Resource { code: code.to_string(), skill: "mining".to_string(), level,
            drops: vec![DropRate { code: "mithril_ore".to_string(), rate: 1, min_quantity: 1, max_quantity: 1 }] };
        let k = Knowledge::build(
            vec![r("deep_rocks", 30), r("z_rocks", 20), r("a_rocks", 20), r("untiled_rocks", 5)],
            vec![tile(1, 1, Some("deep_rocks")), tile(2, 2, Some("z_rocks")), tile(3, 3, Some("a_rocks"))],
            vec![], vec![],
        );
        // untiled_rocks (nv 5) sem tile não conta; empate nv 20 → código "a_rocks".
        assert_eq!(k.lowest_level_source("mithril_ore").map(|r| r.code.as_str()), Some("a_rocks"));
        assert!(k.lowest_level_source("nope").is_none());
    }

    #[test]
    fn indexes_grand_exchange_and_npc_tiles() {
        let t = |x, y, ty: &str, c: &str| MapTile { x, y, interactions: MapInteractions { content: Some(MapContent { type_: ty.into(), code: c.into() }) }, ..Default::default() };
        let k = Knowledge::build(vec![], vec![
            t(5, 1, "grand_exchange", "grand_exchange"), t(9, 9, "grand_exchange", "grand_exchange"),
            t(3, 3, "npc", "tailor"), t(-1, 0, "npc", "tailor"), t(6, 5, "npc", "sorceress"),
        ], vec![], vec![]);
        // Determinístico: o menor (x, y) quando há vários (não depende da ordem do mapa).
        assert_eq!(k.ge_tile(), Some((5, 1)));
        assert_eq!(k.npc_tiles().get("tailor"), Some(&(-1, 0)));
        assert_eq!(k.npc_tiles().get("sorceress"), Some(&(6, 5)));
        let empty = Knowledge::build(vec![], vec![], vec![], vec![]);
        assert_eq!(empty.ge_tile(), None);
        assert!(empty.npc_tiles().is_empty());
    }
}
