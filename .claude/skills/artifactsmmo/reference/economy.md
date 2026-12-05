# Economia: inventário, banco, Grand Exchange, tasks

## Inventário

- 20 slots (itens diferentes), até 100 itens no total; a capacidade cresce 2 por nível
- Bolsa (`bag`) equipável expande a capacidade

## Banco

- Compartilhado entre todos os personagens da conta
- 50 slots base; expansões de +20 slots cada
- 1ª expansão: 3.500 ouro; dobra a cada uma, até o teto de 448.000
- Itens: corpo é um **array** `[{code, quantity}]`, 3s por item diferente
- Ouro: sem limite de quantidade (`{quantity}`)
- Exige estar num mapa com banco
- `GET /my/bank` (ouro e slots) e `GET /my/bank/items` (página de até 1.000)

## Grand Exchange

- Ordem de venda: o item sai do inventário na criação; quantidade 1–100
- Comprar de uma ordem de venda (`buy`): item entra no inventário na hora
- Ordem de compra: `preço × quantidade` é debitado na criação; itens comprados vão para **pending items**
- Atender ordem de compra (`fill`): ouro na hora; não pode ser a própria
- Cancelar: venda devolve o item ao inventário (precisa de espaço); compra devolve o ouro
- Máximo de 100 ordens ativas (venda + compra) por conta
- Criar, atender, comprar e cancelar exigem estar num mapa com Grand Exchange
- Histórico por item (7 dias): `GET /grandexchange/history/{code}`
- Observado ao vivo: ouro de venda atendida por outro jogador cai no **ouro do banco**

## Tasks

- Dois tipos: matar monstros ou entregar itens; o tipo depende do Tasks Master visitado
- Completar e cancelar exigem o Tasks Master do tipo da task
- Cancelar custa 1 `tasks_coin` (que precisa estar no inventário)
- 6 coins trocam por uma recompensa aleatória (`task/exchange`); o Tasks Trader vende itens específicos

| Tipo | Nível | Ouro | Coins |
|------|-------|------|-------|
| itens | 1–14 | 150 | 2 |
| itens | 15–29 | 250 | 3 |
| itens | 30–40 | 350 | 4 |
| itens | 41+ | 300 | 4 |
| monstros | 1–14 | 200 | 3 |
| monstros | 15–29 | 300 | 4 |
| monstros | 30+ | 500 | 5 |

## Give

`give/item` (1–20 itens) e `give/gold` transferem entre personagens da própria conta no **mesmo mapa**.

## Pending items

Fila da conta para recompensas de conquistas, ordens de compra, raids e season. `GET /my/pending_items`; qualquer personagem resgata com `claim_item/{id}` (precisa de espaço).
