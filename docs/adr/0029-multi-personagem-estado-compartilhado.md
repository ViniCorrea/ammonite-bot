# ADR-0029: Multi-personagem por estado de conta compartilhado, papéis e quadro de pedidos

- **Status:** Aceito (substitui o [ADR-0009](0009-coordenacao-atores-canais.md))
- **Data:** 2026-11-27 (registrado retroativamente em 2026-12-05)
- **Relacionado:** spec `2026-11-27-multichar-design`; ADR-0010 (banco), ADR-0028 (runtime), ADR-0030 (planejador), ADR-0031 (gasto)
- **Implementação:** ✅ `supervisor.rs`, `brain/account.rs`, `brain/profile.rs`, `brain/requests.rs`.

## Contexto

A conta gratuita permite 5 personagens, que somam para o mesmo total de pontos de conquista. Skills são por personagem. Banco, ouro, ordens do GE e limites de taxa são divididos: sem coordenação, dois personagens podem gastar o mesmo ouro ou disputar o mesmo estoque.

## Decisão

1. **Um processo, uma task por personagem**, cada uma rodando o mesmo laço `live`.
2. **Estado de conta num `AccountState` só**, atrás de `Arc<tokio::sync::Mutex<_>>`. O acesso é por uma closure síncrona (`AccountHandle::with`), então o lock nunca atravessa um `.await`.
3. **Papéis** (`fighter`, `miner`, `woodcutter`, `crafter`, `generalist`) **enviesam** o score da L1; não proíbem nada.
4. **O banco é o ponto de troca:** quem não consegue produzir um item posta um pedido; um produtor o atende, deposita, e a unidade fica reservada para o solicitante. Pedidos têm prazo e teto.
5. **Supervisor:** a falha de um personagem não para os outros; reinício com backoff, até 5 por hora, depois uma pausa de 30 min.

## Alternativas consideradas

- **Cinco processos do SO:** trivial, mas sem teto de gasto nem refresh em comum, e com 5× as leituras de mercado.
- **Escalonador central que emite cada ação:** máxima otimização, mas reescreve a L1 e é frágil.
- **Atores e canais (ADR-0009):** não foi o construído. O que se divide é sobretudo estado (banco, teto de gasto, pedidos), lido e alterado de forma curta e síncrona.

## Consequências

- Teto e reserva de ouro valem para a conta inteira.
- O estado compartilhado vive em memória; o que sobrevive a um reinício é só o que tem arquivo próprio (controle do operador, registro de economia).
- Um lock único é um ponto central; suficiente para 5 personagens.
- Papéis são fixos, definidos por `ARTIFACTSMMO_CHARACTERS`.
