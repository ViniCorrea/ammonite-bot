---
name: artifactsmmo
description: Conhecimento sobre o jogo ArtifactsMMO (mecânicas, cooldowns, mapas, combate, crafting, economia, equipamentos, NPCs) e convenções da API oficial (api.artifactsmmo.com). Use sempre que a tarefa envolver o jogo ArtifactsMMO, o personagem do jogador, ou chamadas à API do jogo.
---

# ArtifactsMMO — conhecimento do jogo

ArtifactsMMO é um MMORPG jogado inteiramente via API HTTP. Cada personagem executa uma ação por vez (mover, lutar, coletar, criar item, etc.), aguarda o cooldown resultante, e repete. Loop básico de um bot:

1. Verificar estado do personagem (posição, cooldown, inventário)
2. Decidir e enviar a próxima ação
3. Aguardar até `cooldown.expiration` antes de enviar a ação seguinte

Conferido em 2026-12-05 contra a doc oficial e o OpenAPI, com o servidor na versão **9.0.0** (season 9, "Altar of Sacrifice"). `GET /` devolve a versão, a season e os rate limits atuais: se a versão mudou, releia o [changelog](https://docs.artifactsmmo.com/changelog/) antes de confiar nestes arquivos.

## Referências

- [api-basics.md](reference/api-basics.md) — autenticação, rate limits, códigos de erro
- [actions-and-cooldowns.md](reference/actions-and-cooldowns.md) — tipos de ação e duração de cooldown
- [game-world.md](reference/game-world.md) — mapas, coordenadas, camadas, movimento
- [combat.md](reference/combat.md) — sistema elemental, dano, atributos de combate
- [skills-and-crafting.md](reference/skills-and-crafting.md) — as 8 profissões, XP, crafting
- [economy.md](reference/economy.md) — inventário, banco, Grand Exchange, tasks, give, itens pendentes
- [equipment.md](reference/equipment.md) — slots de equipamento, utilities, runas, consumíveis
- [npcs.md](reference/npcs.md) — merchants e traders
- [seasons-and-events.md](reference/seasons-and-events.md) — seasons, conquistas, eventos, raids, altar

## Importante: schemas exatos de endpoints

Os arquivos acima descrevem **mecânicas e conceitos**, não o schema exato de request/response de cada endpoint. Para o schema exato de um endpoint específico (campos, tipos, exemplos), busque ao vivo:

- Referência da API: https://api.artifactsmmo.com/docs/#/
- OpenAPI (público, sem token): https://api.artifactsmmo.com/openapi.json
- Conceitos do jogo: https://docs.artifactsmmo.com

Nunca confie em memória para o schema exato de um endpoint — a API pode ter mudado.
