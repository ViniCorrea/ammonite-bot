# ADR-0022: Efeitos de combate que o bot prova sozinho

- **Status:** Aceito
- **Data:** 2026-12-01
- **Relacionado:** spec `2026-12-01-combat-effects-design`; ADR-0019 (estimador de combate)
- **Implementação:** 🟡 Parcial. Feito: `barrier`, `poison`, `antipoison` em `world/combat.rs`; estado por efeito (`world/effects.rs`); conferência de lutas reais (`world/judge.rs`); luta de prova (`brain/proof.rs`). Falta: os demais efeitos, e as linhas de log de barreira/veneno do jogo, ainda nunca vistas.

## Contexto

Todo monstro com efeito era recusado. As regras do jogo são frases curtas que deixam detalhes em aberto (quando a barreira se refaz, quando o veneno bate), e o simulador oficial exige conta paga. Um modelo errado faria personagens perderem lutas em série.

## Decisão

1. **Um simulador só** para escolher luta, equipamento e preço no planejador. Sem efeitos, o caminho é o calibrado de antes.
2. **Cada efeito nasce não provado** e o monstro que o usa continua recusado.
3. **O bot prova sozinho.** Quando um personagem passa na régua normal (95% de vitórias, 30% de vida) contra um monstro com um único efeito por provar, ele faz UMA luta, de vida cheia e com o equipamento que já usa. Fixado ou pausado não é desviado.
4. **Toda luta com efeito é conferida** turno a turno. Bateu **e o efeito chegou a agir** (o veneno tirou vida, a barreira foi refeita e levou um golpe, o antídoto foi usado) → confiável; bateu sem agir → sem veredito. Só vai à prova quem a luta prevista faz o efeito agir. Divergiu → recusado, mesmo se já era confiável. Linha desconhecida → sem veredito.
5. Estado em `effects.json`, junto da versão das regras (`RULES_VERSION`).

## Alternativas descartadas

- **Confiar no texto das regras:** um erro passaria despercebido.
- **Simulador do jogo:** exige assinatura; o bot deixaria de ser autossuficiente.

## Consequências

- A primeira prova provavelmente termina sem veredito: o formato das linhas de barreira e veneno é desconhecido. A luta fica em `logs/effects/` para virar teste.
- O bot não equipa nem repõe antídoto sozinho.
- Enquanto ninguém for forte o bastante, os efeitos seguem não provados.
