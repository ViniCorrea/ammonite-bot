# API — básico

## Autenticação

- Header: `Authorization: Bearer <token>`
- Token obtido em https://artifactsmmo.com/account
- Headers recomendados em toda requisição: `Accept: application/json`, `Content-Type: application/json`

## Rate limits

Por tipo de endpoint (compartilhado por IP):

| Tipo | Limite |
|------|--------|
| Account | 10 req/s |
| Data | 10 req/s |
| Action | 10 req/s |
| Simulation | 1 req/s |

Excedeu o limite → HTTP 429. Consulte `GET /my/rates` para ver o restante e o tempo de reset por janela (segundo/minuto/hora).

## Formato de erro

```json
{
  "error": {
    "code": 452,
    "message": "Failed to parse token. Token is missing or empty."
  }
}
```

Sempre checar `error.code`, não só o status HTTP.

## Códigos de erro conhecidos

| Código | Significado |
|--------|-------------|
| 404 | Não encontrado |
| 422 | Payload inválido |
| 429 | Muitas requisições |
| 500 | Erro fatal do servidor |
| 452 | Token inválido |
| 453 | Token expirado |
| 454 | Token ausente |
| 483 | HP insuficiente |
| 484 | Máximo de utilitários equipados |
| 485 | Item já equipado |
| 486 | Personagem bloqueado |
| 487 | Sem tarefa ativa |
| 488 | Tarefa não completada |
| 489 | Já possui tarefa |
| 490 | Já está neste mapa |
| 491 | Erro de slot de equipamento |
| 492 | Ouro insuficiente |
| 493 | Nível de skill insuficiente |
| 494 | Nome de personagem em uso |
| 495 | Máximo de personagens atingido |
| 496 | Condição não atendida |
| 497 | Inventário cheio |
| 498 | Personagem não encontrado |
| 499 | Cooldown ativo |
| 460 | Ouro insuficiente (banco) |
| 461 | Transação de banco em progresso |
| 462 | Banco cheio |
| 479 | Grand Exchange: quantidade máxima atingida |
| 480 | Grand Exchange: sem estoque |
| 482 | Grand Exchange: preço incorreto |
| 431 | Grand Exchange: sem pedidos |
| 433 | Grand Exchange: máximo de pedidos atingido |
| 438 | Grand Exchange: pedido não pertence a você |
| 441 | NPC não vende |
| 442 | NPC não compra |
| 595 | Mapa: caminho não encontrado |
| 596 | Mapa: bloqueado |
| 597 | Mapa: não encontrado |

(Lista completa e sempre atualizada em https://docs.artifactsmmo.com/api_guide/response_codes/)
