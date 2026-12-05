---
name: rust-performance
description: Use ao escrever ou revisar código Rust neste projeto — checklist de decisões orientadas a performance (onde otimizar, ownership, stack vs heap, dispatch, zero-copy, serialização, async, clone).
---

# Rust performance — conceitos centrais

Aplica-se a todo código Rust deste projeto. Cada seção tem um exemplo concreto do código real — o documento cresce quando um caso novo aparece, não antecipa tópicos abstratos.

O objetivo aqui é duplo: (1) tomar decisões defensáveis de performance/arquitetura, e (2) servir de material de aprendizado — sempre explicar o **porquê** e o **como funciona por dentro**, comparando com C#, Python e JS/Node quando houver paralelo útil.

---

## 0. O primeiro filtro: onde performance importa (aplicar ANTES de qualquer micro-otimização)

Antes de otimizar qualquer coisa, responder nesta ordem:

1. **Isto é hot path?** Roda muitas vezes (loop apertado, por request, por item de um arquivo grande)? Se **não** → pare. Deixe legível. Otimizar código frio é desperdício de esforço e legibilidade (*premature optimization*).
2. **É CPU-bound ou I/O-bound?**
   - **CPU-bound**: o gargalo é a conta do processador → micro-otimizações importam (alocações, cópias, layout de memória).
   - **I/O-bound**: o gargalo é *esperar* (rede, disco, banco) → o processador fica ocioso; economizar nanossegundos de CPU é invisível. As alavancas são outras: **reúso de conexão, concorrência, cache, evitar requests redundantes**.
3. **Só então**, se for hot path E CPU-bound → aí sim: alocações, `&str` vs `String`, evitar árvores dinâmicas, etc.

A maioria dos "otimizadores de tudo" pula direto pro passo 3. Fazer 1 e 2 primeiro é o que separa sênior de júnior.

**Exemplo concreto neste projeto:** o cliente HTTP (`src/client/http.rs`) e o parser (`src/repl.rs::parse_command`) são **cold path e I/O-bound** — cada ação espera rede (dezenas de ms) + cooldown (segundos). Micro-otimizar alocações ali é irrelevante. Por isso as otimizações CPU-side estão apenas *anotadas* com `// PERF:`, não aplicadas.

---

## 1. Ownership / borrowing

- **Por que existe:** Rust garante segurança de memória (sem use-after-free, sem data races) em tempo de compilação, sem garbage collector. O custo é pago em complexidade da linguagem, não em runtime — ao contrário de C#/Python/JS, que pagam com um GC rodando em runtime.
- Preferir passar **referências** (`&T`, `&mut T`) quando a função só precisa ler/alterar temporariamente.
- **Mover** (`T` por valor) quando a função precisa realmente possuir o dado (guardá-lo numa struct de longa duração, mandá-lo pra outra thread).

**Exemplo concreto:**
- `src/game.rs`: `status<C: ActionClient>(client: &C, ...)` — só **empresta** o cliente por chamada, porque as funções auxiliares não precisam ser donas.
- `src/main.rs`: é o dono do `HttpGameClient` e o divide por `Arc` entre as tasks dos personagens; as funções de `game.rs` só pegam emprestado. Padrão típico: **o topo é dono, os auxiliares pegam emprestado.**
- `HttpGameClient` guarda `base_url: String` e `token: String` (owned, não `&str`), porque precisa que esses dados sobrevivam a todas as chamadas futuras — se fossem `&str`, propagariam lifetime pra struct inteira.

---

## 2. Stack vs heap

- Valores de tamanho conhecido em compilação (structs simples, arrays fixos, primitivos, enums) vivem na **stack** — alocar/desalocar é só ajustar um ponteiro, praticamente grátis, e o dado fica quente no cache.
- `String`, `Vec<T>`, `Box<T>` alocam no **heap** — mais lento (chamada ao alocador), menos previsível (fragmentação), e uma indireção de ponteiro (possível cache miss). Necessário para tamanho dinâmico ou dados que sobrevivem ao escopo que os criou.
- Preferir stack quando não há necessidade real de posse ou crescimento dinâmico.

**Exemplo concreto — `enum Command` (`src/repl.rs`):** o valor vive na stack como um *discriminante* (tag dizendo qual variante) + espaço para a maior variante; um `Status` ocupa o mesmo tamanho de um `GeSell`, porque as variantes compartilham o mesmo bloco (união etiquetada). Variantes com `String` guardam na stack só o cabeçalho (ponteiro, tamanho, capacidade); o texto fica no heap.

**Exemplo concreto — `Vec` vs alternativas (`parse_command`):** `input.split_whitespace().collect::<Vec<&str>>()` faz **1 alocação no heap** pro `Vec`. Alternativas para hot path:

| abordagem | alocação | legibilidade | quando usar |
|---|---|---|---|
| `Vec<&str>` (atual) | 1 heap | ótima | cold path (nosso caso) |
| `ArrayVec<&str, N>` (crate `arrayvec`) | zero (stack) | ótima — mantém o slice pattern | hot path, cap fixo conhecido |
| casar no iterador (`.next()`) | zero | ruim — checagem de aridade manual | hot path extremo, sem deps |

`ArrayVec` é o ponto ótimo: array de tamanho fixo na stack, zero heap, e ainda permite `match parts.as_slice()`. Prima: `SmallVec` (inline enquanto couber, transborda pro heap).

---

## 3. Dispatch estático vs dinâmico

- **Genéricos** (`fn f<T: Trait>(x: T)`) → *monomorphization*: o compilador gera uma cópia especializada por tipo concreto. Chamada resolvida em compilação, sem indireção, permite inlining — *zero-cost abstraction*.
- **`dyn Trait`** → vtable: chamada resolvida em runtime via ponteiro de função. Pequeno custo por chamada, impede inlining. Necessário só quando o tipo concreto só é conhecido em runtime (ex.: lista heterogênea de implementações).

**Exemplo concreto — `ActionClient` / `DataClient` (`src/client/mod.rs`):** usados sempre como genéricos (`status<C: ActionClient>`), nunca como `dyn`. Só existe uma implementação real (`HttpGameClient`) + os mocks de teste, todos resolvidos em compilação. Contraponto no mesmo projeto: as ações GOAP são `Box<dyn Action>`, porque o planejador percorre uma lista heterogênea (ADR-0006).

**Consequência importante:** por usarmos sempre genéricos, podemos usar `async fn` **nativo** na trait (estabilizado no Rust 2024) sem precisar do crate `async_trait` — que faria `Box`ing do Future no heap por chamada. Static dispatch + async fn nativo = zero alocação extra pela abstração.

**Sobre o `#[allow(async_fn_in_trait)]`:** o lint alerta que a trait não promete que o Future seja `Send`. As tasks por personagem (`tokio::spawn`, runtime multi-thread) exigem `Send`, mas o `spawn` é chamado com o tipo concreto conhecido, e aí o compilador verifica o Future real. A promessa só faria falta para quem precisasse dela de forma genérica; como o crate é interno, o `allow` fica na trait, com comentário justificando. Silenciar lint sem justificativa é *code smell*; com justificativa é engenharia. (Análogos: `#pragma warning disable` em C#, `// eslint-disable-next-line` em JS.)

---

## 4. Zero-copy: `&str` vs `String`

- `&str` é uma **fatia** (ponteiro + tamanho) apontando pra dentro de um buffer existente — **não copia texto**.
- `String` é dona de um buffer no heap — copiar/criar aloca.

**Exemplo concreto — `split_whitespace` (`parse_command`):** devolve `&str` que apontam pra dentro do `input` original, sem duplicar nenhuma palavra. Contraste com as linguagens que o time conhece:
- **JS** `"a b".split(/\s+/)` → aloca array **e copia** cada substring.
- **Python** `"a b".split()` → lista de objetos `str` novos (cópias).
- **C#** `"a b".Split()` → `string[]` com strings novas.

Nas três, paga-se o container **e** a cópia de cada pedaço. Rust já começa mais barato (fatias zero-copy); o único resíduo é o container (`Vec`), que essas linguagens nem deixam escolher.

---

## 5. Serialização: `json!` vs struct tipado

- `serde_json::json!({...})` monta primeiro uma **árvore dinâmica** (`serde_json::Value` — enum com `Map` + chaves `String` no heap) e só depois serializa pra bytes.
- Um struct com `#[derive(Serialize)]` serializa **direto** pros bytes, sem a árvore intermediária: menos alocação e checado em tempo de compilação (erra o nome de um campo → não compila, em vez de mandar JSON errado silenciosamente).

**Exemplo concreto (`src/client/http.rs::move_character`):** usa `.json(&serde_json::json!({ "x": x, "y": y }))` — aceitável porque é cold path. Em hot path, trocar por:
```rust
#[derive(Serialize)]
struct MoveBody { x: i32, y: i32 }
// ...
.json(&MoveBody { x, y })
```

---

## 6. async em Rust: custo e modelo mental

- **Futures são *lazy*:** um `async fn` não executa nada até receber `.await`. Ele é reescrito pelo compilador numa **máquina de estados** (struct anônima que implementa `Future`), alocada na stack, sem custo de runtime pela abstração. Contraste com **JS**, onde uma `Promise` é *eager* — começa a rodar assim que criada.
- **Rust não tem runtime async embutido.** `async`/`.await` são só sintaxe; é preciso escolher e ligar um runtime (`tokio`). Contraste com **Node**, onde o event loop (libuv) está sempre presente, implícito. Filosofia Rust: "você só paga pelo que usa" — binário sync não carrega runtime async nenhum.
- **`#[tokio::main]`** é um macro que reescreve `async fn main` numa `fn main` síncrona que cria o `Runtime` e chama `.block_on(future)` — a ponte entre o mundo síncrono (que o SO chama) e o assíncrono.

**Alavanca de performance real num código I/O-bound (reúso de conexão):** `HttpGameClient` guarda **um** `reqwest::Client` e o reúsa em toda request. O `reqwest::Client` carrega um pool de conexões — reusá-lo mantém keep-alive (reaproveita TCP+TLS). Criar `Client::new()` por request refaria o handshake TLS a cada chamada. Esta é a otimização que *de fato* importa aqui, não as alocações de CPU.

---

## 7. Cooldown / tempo: relativo vs absoluto (correção antes de performance)

Registro de uma decisão de robustez (não performance, mas arquitetura) tomada em `src/game.rs::wait_for_cooldown`:

- A API dá o cooldown como duração (`total_seconds`, `remaining_seconds`) e como instante absoluto (`expiration`).
- `expiration` **depende dos relógios cliente/servidor estarem sincronizados** (vulnerável a clock skew). Uma duração é imune.
- **O que o bot faz:** dorme `total_seconds − rtt/2`. O cooldown começa quando o servidor processa a ação, antes de a resposta chegar; o `rtt` é medido com `Instant` (relógio monotônico). Descontar só metade do round-trip erra para o lado seguro.
- O 499 continua sendo a autoridade final (o servidor é a fonte da verdade). O cliente propõe, o servidor dispõe.
- Ao arredondar tempo de espera, arredondar **pra cima** (`div_ceil`/ceil), nunca truncar — truncar faz acordar cedo → 499. `num_seconds()` trunca; cuidado.

---

## 8. `clone()` como sinal

- `clone()` "resolve" um erro do borrow checker, mas às vezes esconde um problema de design: dados duplicados desnecessariamente porque o fluxo de ownership não foi pensado.
- Pergunta antes de clonar: **"quem deveria ser o dono deste valor?"** Se a resposta aponta pra reestruturar quem possui o quê, clonar é a saída fácil, não a correta.
- `clone()` é genuinamente necessário quando duas partes precisam de cópias **independentes e mutáveis** do mesmo dado — não apenas leitura compartilhada (aí `&T` basta).
