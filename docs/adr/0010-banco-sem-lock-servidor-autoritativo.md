# ADR-0010: Banco compartilhado sem lock client-side (servidor autoritativo)

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §9.4 (Decisão A4.4); ADR-0009 (coordenação), ADR-0012 (estado)
- **Implementação:** 🟡 Parcial — `deposit` existe (`game::deposit`) e o servidor já é a fonte da verdade. **Falta o tratamento do `461`** (transação de banco em progresso): o Executor hoje retenta `Network`/`499`/`429`, mas ainda não `461` — ele entra junto com o multi-personagem, único cenário em que há contenção de banco.

## Contexto

O banco da conta é **compartilhado entre todos os personagens** — é o meio pelo qual o suporte alimenta o principal. Vários personagens depositando/sacando ao mesmo tempo é, à primeira vista, um problema clássico de concorrência sobre um recurso compartilhado.

## Decisão

**Não manter um banco em memória protegido por lock.** O estado do banco vive **no servidor**; cada operação é uma transação autoritativa do servidor. Se dois personagens operam ao mesmo tempo, a API devolve `461 (transação de banco em progresso)`, que tratamos como **retry** (igual ao `499` de cooldown).

## Alternativas consideradas

- **Banco replicado em memória protegido por `Arc<Mutex<Bank>>`** — rejeitada: duplicaria um estado cuja verdade está no servidor, criando risco de divergência (nosso cache vs. realidade), além da contenção de lock. O servidor já serializa as transações.
- **Coordenador serializando todo acesso ao banco** (fila central de operações de banco) — rejeitada por ora: complexidade desnecessária; o `461` + retry já resolve os raros conflitos. Poderia ser reconsiderado se a contenção se mostrar frequente (improvável com ~5 personagens).

## Consequências

**Positivas:**
- Elimina o problema *mais difícil* da concorrência empurrando o estado compartilhado para o serviço autoritativo (um princípio de arquitetura valioso).
- A coordenação (ADR-0009) fica sobre *intenção/papéis* (quem coleta o quê), não sobre travar dados.
- Sem risco de cache de banco divergente.

**Negativas / trade-offs:**
- Requer tratar `461` com retry/backoff no cliente. Trivial — já temos o padrão do `499`.
- Conflitos são resolvidos reativamente (retry), não prevenidos. Aceitável dada a baixa frequência.

**Notas:**
- Generaliza para todo o design: o servidor é a fonte da verdade (design §2.2). Vale para `499`, `429`, `461`.
