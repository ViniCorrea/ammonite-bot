# Economia: inventário, banco, Grand Exchange, tasks

## Inventário

- 20 slots, até 100 itens no total (cresce 2 por nível do personagem)
- Bolsa (bag) equipável expande a capacidade

## Banco

- Compartilhado entre todos os personagens da conta
- 50 slots base; expansões de +20 slots cada
- Custo da 1ª expansão: 3.500 ouro; dobra a cada expansão subsequente, até um teto de 448.000
- Depósito/saque de item: 3s de cooldown por item diferente; ouro não tem cooldown nem limite de quantidade
- Requer estar num mapa com banco

## Grand Exchange

- Ordens de venda: item sai do inventário na criação da ordem; quantidade de 1 a 100
- Ordens de compra: `preço × quantidade` em ouro é debitado do personagem na criação, como garantia; reembolsado se cancelada
- Limite de 100 ordens ativas (venda + compra) por conta
- Requer estar num mapa com Grand Exchange
- Itens comprados via ordem de compra vão para "pending items"
- Histórico de transações consultável (últimos 7 dias)

## Tasks

- Dois tipos: matar monstros específicos, ou entregar itens
- Distribuídas por NPCs "Tasks Master"; o tipo de tarefa depende de qual Tasks Master foi visitado
- Recompensa em ouro + task coins (ex.: tarefas de item nível 1-14 → 150 ouro + 2 task coins; nível 41+ → 300 ouro + 4 task coins; monstro nível 30+ → 500 ouro + 5 task coins)
- Task coins trocam por recompensa aleatória (6 moedas) ou itens específicos com o Tasks Trader; cancelar tarefa custa 1 moeda
