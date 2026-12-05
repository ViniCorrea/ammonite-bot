# ADR-0036: O projeto passa a se chamar ammonite-bot

- **Status:** Aceito
- **Data:** 2026-12-05
- **Relacionado:** ADR-0020 e ADR-0021 (interface e serviço que mudam de nome)
- **Implementação:** 🟡 Parcial: código, interface e docs renomeados; falta a troca do repositório, do serviço, das pastas e do app no Windows.

## Contexto

O projeto se chamava `artifactsmmo`, o mesmo nome do jogo. Um cliente com o nome do jogo parece o próprio jogo.

## Decisão

1. **Nome:** `ammonite-bot` onde o nome identifica o projeto, `ammonite` no dia a dia, `AMMOnite` na tela. A amonite é um fóssil (um artefato) e carrega "MMO" no nome.
2. **Identidade:** concha de câmaras (cinco acesas, uma por personagem). "A" no verde do site do jogo (`#009f70`, de Artifacts), "MMO" e o destaque da interface em menta (`#8ee6c4`), "nite" apagado. Cores de estado, atividade e gráficos não mudam.
3. **Sem fallback** para `ARTIFACTSMMO_*`: o boot recusa e cita os nomes, porque ignorar em silêncio um token antigo deixaria o controle aberto.
4. **Sem migração** das preferências do app desktop: o identificador novo é um app novo.

## O que mantém o nome antigo

Tudo que se refere ao jogo: URLs da API, a skill `artifactsmmo` e o texto sobre o ArtifactsMMO. Os ADRs anteriores são histórico e não foram reescritos.

## Consequências

- Quem tem `.env` antigo precisa renomear as variáveis.
- `ammonite` já é um crate e uma ferramenta de Scala; por isso o nome público é `ammonite-bot`.
