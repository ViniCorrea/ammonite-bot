// Lógica PURA de comida: o que comer no lugar de descansar, o que sacar do banco e o que pedir
// para um produtor cozinhar. Comer leva 3 s; descansar leva 1 s por 5 HP (um lutador com ~365 de
// HP passava ~70 s por descanso). Nada aqui faz I/O: quem decide é brain::utility.
use crate::brain::account::MAX_REQUEST_QTY;
use crate::models::{InventorySlot, ItemStack, Skills};
use crate::world::knowledge::Knowledge;

/// Fração máxima do inventário ocupada por comida (o resto é para os drops: bem abaixo do
/// DEPOSIT_FULL, senão o lutador iria ao banco a cada poucas lutas).
pub const FOOD_MAX_FRAC: f64 = 0.3;
/// Ocupação máxima do inventário depois de sacar comida (a mesma folga do saque de gear).
const AFTER_WITHDRAW_MAX_FULL: f64 = 0.75;
/// Estoque de comida pronta (mochila + banco), em "HPs cheios", abaixo do qual se pede cozimento.
pub const STOCK_MEALS: i64 = 10;
/// Tamanho de um pedido de cozimento: grande o bastante para valer a viagem do produtor.
const COOK_BATCH: i32 = 50;
const COOK_MIN: i32 = 10;
/// A API aceita no máximo 100 unidades por pilha num saque/uso.
const API_BATCH: i32 = 100;

/// HP que uma unidade de `code` cura para este personagem; None se não é comida que ele possa usar.
// PERF: busca linear nos efeitos/condições (≤ 3 de cada); caminho frio entre cooldowns.
pub fn heal(k: &Knowledge, code: &str, level: i32, skills: &Skills) -> Option<i32> {
    let item = k.item(code)?;
    if item.type_ != "consumable" || !item.conditions.iter().all(|c| c.met(level, skills)) {
        return None;
    }
    item.effects.iter().find(|e| e.code == "heal" && e.value > 0).map(|e| e.value)
}

fn have(inventory: &[InventorySlot], code: &str) -> i32 {
    inventory.iter().filter(|x| x.code == code).map(|x| x.quantity.max(0)).sum()
}

// (code, cura, quantidade) da comida na mochila, a mais forte primeiro (empate → menor código).
// PERF: aloca um Vec pequeno com &str emprestados (zero cópia de String); ≤ 20 slots.
fn carried<'a>(k: &Knowledge, inventory: &'a [InventorySlot], level: i32, skills: &Skills) -> Vec<(&'a str, i32, i32)> {
    let mut out: Vec<(&str, i32, i32)> = Vec::new();
    for slot in inventory.iter().filter(|x| x.quantity > 0) {
        if out.iter().any(|(c, _, _)| *c == slot.code) { continue; }
        if let Some(h) = heal(k, &slot.code, level, skills) {
            out.push((&slot.code, h, have(inventory, &slot.code)));
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    out
}

/// O que comer agora: (código, quantidade) para encher o HP, ou None (descanse). A comida mais forte
/// que caiba no HP que falta (sem desperdício); se todas passam, a mais fraca — mas só se falta pelo
/// menos metade da cura dela. `reserved` = códigos que outra coisa precisa (task, pedido, meta).
pub fn meal(k: &Knowledge, inventory: &[InventorySlot], level: i32, skills: &Skills, hp: i32, max_hp: i32,
    reserved: impl Fn(&str) -> bool) -> Option<(String, i32)>
{
    let missing = max_hp - hp;
    if missing <= 0 { return None; }
    let food: Vec<_> = carried(k, inventory, level, skills).into_iter().filter(|(c, _, _)| !reserved(c)).collect();
    let (code, h, qty) = *food.iter().find(|(_, h, _)| *h <= missing)
        .or_else(|| food.last().filter(|(_, h, _)| i64::from(missing) * 2 >= i64::from(*h)))?;
    let want = (i64::from(missing) + i64::from(h) - 1) / i64::from(h); // teto: encher o HP
    let n = want.min(i64::from(qty)).min(i64::from(API_BATCH)) as i32;
    Some((code.to_string(), n))
}

fn carried_heal(k: &Knowledge, inventory: &[InventorySlot], level: i32, skills: &Skills) -> i64 {
    carried(k, inventory, level, skills).iter().map(|(_, h, q)| i64::from(*h) * i64::from(*q)).sum()
}

fn max_food_units(inv_max: u32) -> i32 { (FOOD_MAX_FRAC * f64::from(inv_max)).floor() as i32 }

/// Quanto de cada comida o Deposit deve deixar na mochila (as mais fortes, até FOOD_MAX_FRAC).
pub fn keep(k: &Knowledge, inventory: &[InventorySlot], level: i32, skills: &Skills, inv_max: u32) -> Vec<(String, i32)> {
    let mut left = max_food_units(inv_max);
    carried(k, inventory, level, skills).into_iter().filter_map(|(c, _, q)| {
        let n = q.min(left);
        left -= n;
        (n > 0).then(|| (c.to_string(), n))
    }).collect()
}

/// Saque de comida: só quando a comida na mochila não enche nem um HP inteiro. Traz as mais fortes
/// do banco até o teto de comida e a folga do inventário; None se nem assim juntaria um HP cheio
/// (não vale a viagem, e evita ir ao banco a cada tick).
#[allow(clippy::too_many_arguments)]
pub fn restock(k: &Knowledge, inventory: &[InventorySlot], bank: &[ItemStack], level: i32, skills: &Skills,
    max_hp: i32, inv_count: u32, inv_max: u32) -> Option<Vec<(String, i32)>>
{
    let held = carried(k, inventory, level, skills);
    let healing = carried_heal(k, inventory, level, skills);
    if healing >= i64::from(max_hp) { return None; }
    let units: i32 = held.iter().map(|(_, _, q)| *q).sum();
    let room = (AFTER_WITHDRAW_MAX_FULL * f64::from(inv_max)).floor() as i64 - i64::from(inv_count);
    let mut left = i64::from(max_food_units(inv_max) - units).min(room).max(0) as i32;
    let mut stock: Vec<(&ItemStack, i32)> = bank.iter()
        .filter_map(|b| heal(k, &b.code, level, skills).map(|h| (b, h)))
        .collect();
    stock.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.code.cmp(&b.0.code)));
    let mut gained = 0i64;
    let mut items = Vec::new();
    for (stack, h) in stock {
        let n = stack.quantity.min(left).min(API_BATCH);
        if n <= 0 { continue; }
        left -= n;
        gained += i64::from(h) * i64::from(n);
        items.push((stack.code.clone(), n));
    }
    (healing + gained >= i64::from(max_hp)).then_some(items)
}

/// Pedido de cozimento: com o estoque pronto (mochila + banco) abaixo de STOCK_MEALS HPs cheios, a
/// comida mais forte que dá para cozinhar com os crus do banco e que `can_cook` aceita (algum
/// produtor tem a skill).
// PERF: varre o catálogo inteiro (~500 itens) quando o estoque está baixo; raro e entre cooldowns.
pub fn cook_request(k: &Knowledge, inventory: &[InventorySlot], bank: &[ItemStack], level: i32, skills: &Skills,
    max_hp: i32, can_cook: impl Fn(&str, i32) -> bool) -> Option<(String, i32)>
{
    let in_bank: i64 = bank.iter()
        .filter_map(|b| heal(k, &b.code, level, skills).map(|h| i64::from(h) * i64::from(b.quantity.max(0))))
        .sum();
    if in_bank + carried_heal(k, inventory, level, skills) >= STOCK_MEALS * i64::from(max_hp) { return None; }
    let mut options: Vec<(i32, &str, i32)> = k.items().filter_map(|item| {
        let recipe = item.craft.as_ref().filter(|c| c.skill == "cooking")?;
        let h = heal(k, &item.code, level, skills)?;
        let batches = recipe.items.iter()
            .map(|i| bank.iter().filter(|b| b.code == i.code).map(|b| b.quantity).sum::<i32>() / i.quantity.max(1))
            .min()?;
        let qty = batches.saturating_mul(recipe.quantity).min(COOK_BATCH).min(MAX_REQUEST_QTY);
        (qty >= COOK_MIN).then_some((h, item.code.as_str(), qty))
    }).collect();
    options.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    options.into_iter().find(|(_, c, q)| can_cook(c, *q)).map(|(_, c, q)| (c.to_string(), q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gear::Condition;
    use crate::world::models::{CraftInfo, Effect, Item, RecipeItem};

    fn item(code: &str, heal: i32, min_level: i32, raw: Option<&str>) -> Item {
        Item {
            code: code.into(), name: code.into(), level: 1, type_: "consumable".into(), subtype: "food".into(),
            craft: raw.map(|r| CraftInfo { skill: "cooking".into(), level: 1, quantity: 1,
                items: vec![RecipeItem { code: r.into(), quantity: 1 }] }),
            effects: vec![Effect { code: "heal".into(), value: heal }],
            conditions: if min_level > 1 { vec![Condition { code: "level".into(), operator: "gt".into(), value: min_level - 1 }] } else { vec![] },
        }
    }
    fn world() -> Knowledge {
        Knowledge::build(vec![], vec![], vec![], vec![
            item("apple", 50, 1, None),
            item("cooked_beef", 150, 5, Some("raw_beef")),
            item("cooked_chicken", 80, 1, Some("raw_chicken")),
        ])
    }
    fn inv(v: &[(&str, i32)]) -> Vec<InventorySlot> {
        v.iter().enumerate().map(|(i, (c, q))| InventorySlot { slot: i as i32, code: c.to_string(), quantity: *q }).collect()
    }
    fn bank(v: &[(&str, i32)]) -> Vec<ItemStack> { v.iter().map(|(c, q)| ItemStack { code: c.to_string(), quantity: *q }).collect() }
    fn s() -> Skills { Skills::default() }
    fn pair(c: &str, q: i32) -> (String, i32) { (c.to_string(), q) }

    #[test]
    fn meal_fills_missing_hp_with_the_strongest_food_that_fits() {
        let k = world();
        let i = inv(&[("apple", 20), ("cooked_beef", 5)]);
        // faltam 260: 2 beef (teto de 260/150)
        assert_eq!(meal(&k, &i, 18, &s(), 105, 365, |_| false), Some(pair("cooked_beef", 2)));
        // faltam 100: beef desperdiçaria → apple ×2
        assert_eq!(meal(&k, &i, 18, &s(), 265, 365, |_| false), Some(pair("apple", 2)));
        // limitado ao que há
        assert_eq!(meal(&k, &inv(&[("apple", 3)]), 18, &s(), 0, 365, |_| false), Some(pair("apple", 3)));
    }

    #[test]
    fn meal_is_none_when_full_barely_hurt_ineligible_or_reserved() {
        let k = world();
        let apples = inv(&[("apple", 9)]);
        assert_eq!(meal(&k, &apples, 18, &s(), 365, 365, |_| false), None);
        assert_eq!(meal(&k, &apples, 18, &s(), 341, 365, |_| false), None, "falta 24 < metade de 50");
        assert_eq!(meal(&k, &apples, 18, &s(), 340, 365, |_| false), Some(pair("apple", 1)));
        assert_eq!(meal(&k, &inv(&[("cooked_beef", 5)]), 4, &s(), 10, 100, |_| false), None, "nível < 5");
        assert_eq!(meal(&k, &apples, 18, &s(), 10, 365, |c| c == "apple"), None);
    }

    #[test]
    fn restock_takes_the_strongest_up_to_the_food_cap() {
        let k = world();
        let b = bank(&[("apple", 400), ("cooked_chicken", 10)]);
        // teto 0.3 × 134 = 40 unidades
        assert_eq!(restock(&k, &[], &b, 18, &s(), 365, 20, 134), Some(vec![pair("cooked_chicken", 10), pair("apple", 30)]));
        // já tem um HP cheio na mochila → não vai
        assert_eq!(restock(&k, &inv(&[("apple", 8)]), &b, 18, &s(), 365, 8, 134), None);
        // folga do inventário (0.75 × 134 = 100)
        assert_eq!(restock(&k, &[], &b, 18, &s(), 365, 90, 134), Some(vec![pair("cooked_chicken", 10)]));
        // não junta um HP cheio → não vale a viagem
        assert_eq!(restock(&k, &[], &bank(&[("apple", 3)]), 18, &s(), 365, 0, 134), None);
        assert_eq!(restock(&k, &[], &b, 18, &s(), 365, 100, 134), None, "sem folga");
    }

    #[test]
    fn keep_holds_the_strongest_food_up_to_the_cap() {
        let k = world();
        let i = inv(&[("apple", 100), ("cooked_chicken", 30)]);
        assert_eq!(keep(&k, &i, 18, &s(), 134), vec![pair("cooked_chicken", 30), pair("apple", 10)]);
    }

    #[test]
    fn cook_request_only_when_stock_is_low_and_someone_can_cook() {
        let k = world();
        let raws = bank(&[("raw_beef", 400), ("raw_chicken", 30)]);
        assert_eq!(cook_request(&k, &[], &raws, 18, &s(), 365, |_, _| true), Some(pair("cooked_beef", 50)));
        // ninguém cozinha beef ainda → galinha, no que o banco permite
        assert_eq!(cook_request(&k, &[], &raws, 18, &s(), 365, |c, _| c == "cooked_chicken"), Some(pair("cooked_chicken", 30)));
        // 400 maçãs = estoque de sobra
        let stocked = bank(&[("raw_beef", 400), ("apple", 400)]);
        assert_eq!(cook_request(&k, &[], &stocked, 18, &s(), 365, |_, _| true), None);
        assert_eq!(cook_request(&k, &[], &bank(&[("raw_beef", 4)]), 18, &s(), 365, |_, _| true), None, "cru insuficiente");
    }
}
