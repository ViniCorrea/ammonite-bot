# artifactsmmo

Cliente/bot em Rust para o jogo [ArtifactsMMO](https://artifactsmmo.com) — projeto de aprendizado de Rust.

## API — invariantes

- Base URL: `https://api.artifactsmmo.com`
- Autenticação: header `Authorization: Bearer <token>`. O token vive em `.env` (nunca commitado).
- **Cooldown é mandatório**: toda resposta de ação inclui um objeto `cooldown` com campo `expiration` (timestamp ISO). Nunca enviar a próxima ação do personagem antes desse instante — resulta em erro 499.
- Erros vêm como `{"error": {"code": ..., "message": ...}}`. Sempre checar o campo `code`, não só o status HTTP.
- Para mecânicas de jogo (combate, crafting, mapas, economia) e convenções de API, ver a skill `artifactsmmo` (`.claude/skills/artifactsmmo/SKILL.md`).
