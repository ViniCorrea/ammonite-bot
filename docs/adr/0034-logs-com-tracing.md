# ADR-0034: Logs com `tracing`, texto para humanos e JSON para consulta

- **Status:** Aceito
- **Data:** 2026-12-05
- **Relacionado:** ADR-0020 (bot como servidor da UI), ADR-0021 (bot como serviço)
- **Implementação:** ✅ Implementado: `logging`. 🟡 Ainda não observado no jogo real.

## Contexto

O log era um módulo próprio que gravava texto livre em `logs/live.log`: sem níveis, sem campos e sem limite de tamanho. Perguntas como "o que mais falhou hoje, com quem?" exigiam busca textual.

## Decisão

1. **Todas as chamadas viram eventos `tracing`**, com nível e campos. O personagem vem de um span.
2. **A mensagem é a frase para humanos; os campos são para consulta.** O texto e o feed da UI mostram só a mensagem, e por isso quase não mudaram. Linhas de comando do operador (`controle:`) nomeiam o personagem no campo `about`, que no JSON sai como `character` sem mudar o texto nem o feed.
3. **Três camadas:** texto (terminal e arquivo), JSON plano e UI.
4. **Pasta `logs/diario/`**, rotação diária, 14 arquivos. A limpeza do `tracing-appender` casa por prefixo e sufixo e apagaria o `live.log` antigo se ficasse ao lado dele.
5. **Dependências nunca abaixo de `WARN`**, mesmo com `RUST_LOG`: um `debug` de rede pode registrar o token da URL da UI.
6. **Um registro por ação** (`event="action"`), só no JSON.
7. **Escrita síncrona:** a saída forçada não perde linhas e o bot é I/O-bound de qualquer forma.

## Alternativas

- **Manter o `log_line` como ponte** e estruturar só os eventos principais: menor, mas deixaria dois estilos e níveis pouco confiáveis.
- **`non_blocking` do appender:** tira o I/O da task, mas perde linhas no `process::exit`.
- **Formatador JSON do `tracing-subscriber`:** aninha os campos do span; o `jq` ficaria mais complicado.

## Consequências

- O caminho do log mudou; scripts que liam `logs/live.log` precisam mudar.
- O JSON é a base natural para o histórico em SQLite.
