# ADR-0005: Estado de planejamento como struct `Copy` tipado

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §7.1 (Decisão A1); ADR-0004 (performance), ADR-0006 (ações), ADR-0007 (A\*)
- **Implementação:** ✅ `brain/plan_state.rs` — `#[derive(Clone, Copy, …, Hash)]`, usado como chave de dedup no A\*. Desvio menor do esboço deste ADR: os campos concretos desta fatia são `pos` + `gathered` (não `inv_count`/flags de item); esses entram quando o crafting exigir novos fatos no estado.

## Contexto

O GOAP planeja sobre estados do mundo: o A\* gera e compara centenas/milhares de estados-candidatos, e mantém um conjunto de "já visitados" para não andar em círculos.

Há **dois "estados do mundo" diferentes**, e confundi-los é um erro clássico:
- **Estado real / Crenças** — o retrato rico vindo da API (`Character` com nome `String`, inventário `Vec`, etc.). Grande, com heap.
- **Estado de planejamento** — a abstração simbólica que o planejador manipula.

Precisamos escolher como representar o **estado de planejamento**.

## Decisão

Um **struct tipado, idealmente `Copy` (na stack)**, contendo **apenas os fatos que as ações leem/alteram**:

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PlanState {
    pos: (i32, i32),
    inv_count: u8,
    // flags/contagens de itens e níveis relevantes ao objetivo...
}
```

Nunca copiar o `Character` gordo para dentro da busca.

## Alternativas consideradas

- **`HashMap<Fact, Value>`** — o que a maioria dos tutoriais de GOAP usa (flexível, fatos dinâmicos). Rejeitada: paga heap + hashing em cada nó da busca, e permite "fato com nome errado" (erro só em runtime). O struct pega isso em compilação.
- **Bitset / inteiro empacotado** (fatos booleanos como bits) — rejeitada: otimização prematura e ilegível. `Copy` num struct já dá custo de cópia mínimo com legibilidade.
- **Reusar o `Character` real como estado de planejamento** — rejeitada: arrasta `String`/`Vec` para dentro da busca, tornando `Hash`/`Eq` caros e frágeis, e não pode ser `Copy`.

## Consequências

**Positivas:**
- `Hash`/`Eq` baratos e corretos → o dedup de estados visitados do A\* funciona bem.
- Espaço de busca tratável (só fatos relevantes).
- Menos memória nos conjuntos aberto/fechado.
- `Copy` (cópia bit-a-bit implícita, sem `.clone()`) é uma lição concreta de Rust.

**Negativas / trade-offs:**
- Menos flexível que o HashMap: adicionar um fato novo ao planejamento exige mexer no struct. Aceitável — e mais seguro (compilador guia).

**Notas importantes:**
- **A justificativa NÃO é latência** (ADR-0004: CPU é de graça). É **correção do dedup, tratabilidade da busca, memória e aprendizado**. Esta correção de ênfase veio de uma observação do usuário e está registrada de propósito.
- Structs com `String`/`Vec` **não** podem ser `Copy` — é o que torna o `PlanState` enxuto obrigatório para o `Copy`.
