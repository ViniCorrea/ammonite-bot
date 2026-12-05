# ADR-0026: Comer no lugar de descansar; o banco abastece e um produtor cozinha

- **Status:** Aceito
- **Data:** 2026-12-05
- **Relacionado:** ADR-0014 (scoring L1)
- **Implementação:** ✅ Implementado: `brain::food` e `brain::utility`. 🟡 Ainda não observado no jogo real.

## Contexto

O lutador passava 35% do tempo descansando (~70 s por descanso). Usar um consumível tem cooldown fixo de 3 s, qualquer que seja a quantidade, e o banco já guardava centenas de maçãs e crus para cozinhar.

## Decisão

1. **Comer é o passo do `Rest`**, não um candidato novo: o score não muda. Com comida na mochila o passo é `Use`; sem ela, `Rest`. A comida que a task, o pedido atendido ou a meta de conquista precisam não é comida.
2. **`FoodRestock`:** só o papel `Fighter`, ferido, com menos de um HP cheio na mochila, saca um lote do banco (até 30% do inventário). O depósito e a venda preservam esse lote.
3. **Cozimento pelo quadro de pedidos:** com menos de 10 HPs cheios de comida pronta (mochila + banco), o lutador pede a comida mais forte que algum produtor consegue cozinhar com os crus do banco. Nenhum mecanismo novo de produção.

## Alternativas consideradas

(Reconstruídas do texto deste ADR; não houve spec.)

- **Continuar só descansando:** o lutador passava 35% do tempo nisso.
- **Um candidato próprio para comer:** desnecessário; comer vira o passo do `Rest`, com o mesmo score.
- **Um mecanismo novo para produzir comida:** o quadro de pedidos já faz isso.

## Consequências

- Personagens fora do papel `Fighter` comem o que já carregam, mas não buscam nem pedem comida; no modo de um personagem (`Generalist`) não há restoque.
- O cozimento depende de haver crus no banco: nada vai pescar ou caçar para cozinhar.
- O produtor que cozinha ganha XP de cooking, o que abre comidas mais fortes com o tempo.
