# ADR-0003: Sem Machine Learning / Reinforcement Learning

- **Status:** Aceito
- **Data:** 2026-07-24
- **Relacionado:** design §1, §12; ADR-0001 (híbrido)
- **Implementação:** ♾️ Princípio em vigor — decisão permanente de escopo; não há ML/RL no código e não há o que "implementar". Serve de guarda-corpo contra reintroduzir a ideia.

## Contexto

O usuário quer que o cérebro "vá evoluindo" jogando sozinho. Há uma ambiguidade importante em "evoluir":

- (a) o **personagem** progride no jogo (nível, equipamento) sob uma lógica que **nós projetamos e entendemos**; ou
- (b) o **algoritmo** aprende sozinho a jogar melhor (Reinforcement Learning) ajustando uma política por recompensa.

Precisamos decidir se (b) faz parte do escopo.

## Decisão

**"Evoluir" significa (a).** Excluímos Machine Learning / RL do projeto. A inteligência vem de arquitetura projetada (Utility + GOAP + Executor), não de uma política aprendida.

## Alternativas consideradas

- **Reinforcement Learning (aprender a política)** — rejeitada por três motivos fatais neste contexto:
  1. **Amostragem inviável:** RL precisa de milhões de tentativas, mas cada ação aqui custa *segundos de cooldown*. Treinar levaria anos de tempo real.
  2. **Caixa-preta:** não se aprende *arquitetura de software* tunando hiperparâmetros; contraria o objetivo didático do projeto.
  3. **Indepurável:** não-determinístico e opaco, impossível de testar do jeito que um projeto de aprendizado precisa.
- **Aprendizado leve / heurísticas adaptativas** (ex.: memorizar melhores locais de recurso descobertos) — *não é ML*, e continua permitido: é só estado/cache, não uma política aprendida. Não conflita com esta decisão.

## Consequências

**Positivas:**
- Sistema determinístico, inspecionável e testável — alinhado ao objetivo de aprender arquitetura.
- Sem infraestrutura de treino, sem dependências pesadas.

**Negativas / trade-offs:**
- O teto de "inteligência" é o que projetarmos explicitamente. Aceitável: é exatamente o que queremos treinar.

**Notas:**
- Se algum dia se quiser experimentar RL, seria um projeto separado, não uma evolução deste cérebro.
