# ADR-0031: Gasto de ouro sem supervisão, com limites duros num guarda único

- **Status:** Aceito
- **Data:** 2026-11-18 (registrado retroativamente em 2026-12-05)
- **Relacionado:** spec `2026-11-18-economy-design`; ADR-0016 (retry), ADR-0027 (registro), ADR-0029 (estado de conta)
- **Implementação:** ✅ `world/market.rs` (`may_spend` e constantes), `brain/economy.rs`, `brain/selling.rs`. Verificação ao vivo incompleta (ver README).

## Contexto

Comprar com ouro economiza dezenas de ações na meta de gear, e vender o excedente repõe o ouro. O bot roda sem ninguém olhando: um erro aqui não se desfaz.

## Decisão

1. **O ouro só economiza ações:** compra-se apenas o que a cadeia da meta pede, de ordens de venda do GE ou de NPCs. Nada de arbitragem nem de ordens de compra.
2. **Um guarda só (`may_spend`)**, usado pelo resolvedor e de novo na emissão do candidato:
   - reserva de **300** de riqueza total (mão + banco) que nunca é gasta;
   - teto de **200** por dia UTC (o design previa 1.000; o código começa baixo até revisar as primeiras compras);
   - na dúvida (entrada inválida ou overflow), não gasta.
3. **Teto de preço:** 1,5 × a mediana recente.
4. **Compra e venda não são repetidas** após erro de rede (ver ADR-0016).
5. Ordens da própria conta nunca entram no book.

## Alternativas consideradas

- **Bot de trading completo** (arbitragem, ordens de compra): risco alto e retorno duvidoso com pouca liquidez.
- **Só comércio com NPC:** perde o GE, onde estão os intermediários baratos.

## Consequências

- Oportunidades acima do teto são perdidas.
- `GOLD_PER_ACTION` (1,0), o câmbio ouro↔ação que decide comprar ou fabricar, é uma estimativa a recalibrar.
- Os limites são constantes: mudá-los exige recompilar.
