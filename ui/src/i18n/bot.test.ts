import { translateBot, translateRole } from "./bot";

// Cada formato que `src/telemetry/convert.rs` escreve: [como chega, inglês, português].
const FORMATS: [string, string, string][] = [
  ["Move to (4, -1)", "Move to (4, -1)", "Ir para (4, -1)"],
  ["Gather", "Gather", "Coletar"],
  ["Rest", "Rest", "Descansar"],
  ["Fight", "Fight", "Lutar"],
  ["Deposit all", "Deposit all", "Depositar tudo"],
  ["Deposit all but 6× copper_ore, 2× egg", "Deposit all but 6× copper ore, 2× egg", "Depositar tudo menos 6× copper ore, 2× egg"],
  ["Craft copper_bar", "Craft copper bar", "Fabricar copper bar"],
  ["Withdraw 6× copper_ore", "Withdraw 6× copper ore", "Sacar 6× copper ore"],
  ["Withdraw 500 gold", "Withdraw 500 gold", "Sacar 500 de ouro"],
  ["Equip 5× small_health_potion (utility1)", "Equip 5× small health potion (utility1)", "Equipar 5× small health potion (utility1)"],
  ["Equip copper_dagger (weapon)", "Equip copper dagger (weapon)", "Equipar copper dagger (weapon)"],
  ["Unequip weapon", "Unequip weapon", "Desequipar weapon"],
  ["Accept task", "Accept task", "Aceitar tarefa"],
  ["Trade 3× egg", "Trade 3× egg", "Entregar 3× egg"],
  ["Cancel task", "Cancel task", "Cancelar tarefa"],
  ["Complete task", "Complete task", "Concluir tarefa"],
  ["Buy 2× from GE order abc123", "Buy 2× from GE order abc123", "Comprar 2× da ordem abc123 do GE"],
  ["Sell 2× iron_bar on GE at 40", "Sell 2× iron bar on GE at 40", "Vender 2× iron bar no GE por 40"],
  ["Cancel GE order abc123", "Cancel GE order abc123", "Cancelar ordem abc123 do GE"],
  ["Buy 2× egg from NPC", "Buy 2× egg from NPC", "Comprar 2× egg do NPC"],
  ["Sell 2× egg to NPC", "Sell 2× egg to NPC", "Vender 2× egg ao NPC"],
  ["Use 2× apple", "Use 2× apple", "Usar 2× apple"],
  ["Recycle 2× copper_ring", "Recycle 2× copper ring", "Reciclar 2× copper ring"],
  ["Kill chicken", "Kill chicken", "Derrotar chicken"],
  ["Farm egg from chicken", "Farm egg from chicken", "Farmar egg de chicken"],
  ["Gather copper_ore at copper_rocks", "Gather copper ore at copper rocks", "Coletar copper ore em copper rocks"],
  ["Do tasks", "Do tasks", "Fazer tarefas"],
  ["Level up", "Level up", "Subir de nível"],
  ["Buy egg from farmer", "Buy egg from farmer", "Comprar egg de farmer"],
  ["Sell egg to farmer", "Sell egg to farmer", "Vender egg para farmer"],
  ["Use apple", "Use apple", "Usar apple"],
  ["Craft and recycle copper_ring", "Craft and recycle copper ring", "Fabricar e reciclar copper ring"],
  ["Done", "Done", "Concluído"],
  ["Unblock", "Unblock", "Destravar"],
];

it.each(FORMATS)("translates_%s", (raw, en, pt) => {
  expect(translateBot(raw, "en")).toBe(en);
  expect(translateBot(raw, "pt-BR")).toBe(pt);
});

it("unknown_sentences_pass_through", () => {
  expect(translateBot("Teleport to the_moon now", "pt-BR")).toBe("Teleport to the moon now");
  expect(translateBot("", "pt-BR")).toBe("");
});

it("joined_timeline_labels_translate_part_by_part", () => {
  expect(translateBot("Gather · Craft copper_bar · Deposit all +2", "pt-BR")).toBe(
    "Coletar · Fabricar copper bar · Depositar tudo +2",
  );
});

it("roles_translate_and_unknown_ones_pass_through", () => {
  expect(translateRole("woodcutter", "pt-BR")).toBe("Lenhador");
  expect(translateRole("woodcutter", "en")).toBe("Woodcutter");
  expect(translateRole("deep_diver", "pt-BR")).toBe("Deep diver");
});
