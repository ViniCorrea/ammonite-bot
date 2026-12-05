# API — básico

## Autenticação

- Header: `Authorization: Bearer <token>` (o prefixo `Bearer` é obrigatório; sem token → 452)
- Token obtido em https://artifactsmmo.com/account
- Headers recomendados em toda requisição: `Accept: application/json`, `Content-Type: application/json`

## Rate limits

Por IP, compartilhados entre todos os endpoints do mesmo balde:

| Balde | /segundo | /minuto | /hora |
|------|--------|--------|--------|
| account (e token) | 10 | — | 300 |
| data | 10 | 200 | 2.000 |
| action | 10 | 100 | 5.000 |
| simulation | 1 | — | — |

- Os valores atuais vêm em `GET /`; o restante de cada janela em `GET /my/rates`.
- Todas as ações de personagem dividem o balde `action`; todo `GET` de catálogo, banco, mercado, personagens e logs usa `data`.
- Excedeu → HTTP 429. O bot se limita a 79% de cada janela (`src/client/limiter.rs`).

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

## Códigos de erro

| Código | Significado |
|--------|-------------|
| 404 | Não encontrado |
| 422 | Payload inválido |
| 429 | Muitas requisições |
| 500 | Erro fatal do servidor |
| **Conta** | |
| 451 | Conta não é membro |
| 452 / 453 / 454 | Token inválido / expirado / ausente |
| **Personagem** | |
| 474 | A task não é essa |
| 475 | Itens demais para a task |
| 483 | HP insuficiente |
| 484 | Máximo de utilitários equipados |
| 485 | Item já equipado |
| 486 | Personagem bloqueado (ação em andamento) |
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
| **Item** | |
| 472 | Equipamento inválido |
| 473 | Item não reciclável |
| 476 | Consumível inválido |
| 478 | Item ausente / quantidade insuficiente |
| **Grand Exchange** | |
| 431 | Sem ordens |
| 433 | Máximo de ordens atingido |
| 434 | Itens demais |
| 435 | Ordem da própria conta |
| 436 | Transação em andamento |
| 437 | Item não negociável |
| 438 | Ordem não é sua |
| 479 | Quantidade máxima |
| 480 | Sem estoque |
| 482 | Preço divergente |
| **Banco** | |
| 460 | Ouro insuficiente no banco |
| 461 | Transação de banco em andamento |
| 462 | Banco cheio |
| **Mapa** | |
| 595 | Caminho não encontrado |
| 596 | Mapa bloqueado |
| 597 | Mapa não encontrado |
| 598 | Conteúdo não encontrado no mapa (tile errado para a ação) |
| **NPC** | |
| 441 | NPC não vende |
| 442 | NPC não compra |
| **Eventos / raids / altar** | |
| 563 / 564 / 566 / 571 | Gems insuficientes / evento não encontrado / em cooldown / não comprável |
| 567 / 568 / 569 | Raid inativa / recurso inválido / bloqueada |
| 570 | Limite do assistente |
| 574–577 | Oferenda: já completada / indisponível / já escolhida / não aceita |

Lista completa e atualizada: https://docs.artifactsmmo.com/api_guide/response_codes/
