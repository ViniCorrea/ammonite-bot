# ADR-0021: O bot é um serviço que sobe parado (Start/Stop pela interface)

- **Status:** Aceito
- **Data:** 2026-12-01
- **Relacionado:** spec `2026-12-01-bot-start-stop-design`; ADR-0020 (bot como servidor da interface)
- **Implementação:** ✅ Implementado: `src/fleet.rs`, `AccountHandle::reset_for_new_run`, rotas `start`/`stop`, `live --ui --idle`, `deploy/artifactsmmo-bot.service`, botão na interface (protocolo 5).

## Contexto

O operador quer abrir o aplicativo, ver se o bot está jogando e iniciar ou parar com um clique, sem terminal. O bot nunca deve começar a jogar sozinho. A interface é um cliente de rede (ADR-0020), então não havia a quem mandar um Start com o processo morto.

## Decisão

1. **O processo do bot fica no ar e a frota é que liga e desliga.** `BotSwitch` guarda `stopped → starting → running → stopping`; `drive` executa uma frota por Start. Um serviço de usuário do systemd roda `live --ui --idle`.
2. **Cada Start recomeça o estado de conta do `Default`**, carregando só uma lista explícita (controle do operador, gasto do dia, preços pagos, renda, ordens próprias e quem as criou, calibração do planejador). Um campo novo fica de fora por padrão. Cliente HTTP, limitador de taxa e mundo duram o processo.
3. **Comandos por HTTP**, com o mesmo token e guarda de origem dos demais.

## Alternativas descartadas

- **Um lançador separado** que sobe e mata o processo do bot: segundo programa, porta e conexão; o gasto diário (não persistido) zeraria a cada Start.
- **O Tauri chamando `wsl.exe`:** só desktop; quebra a regra de a interface ser um cliente de rede.

## Consequências

- Um build novo exige `systemctl --user restart artifactsmmo-bot`.
- Serviços do systemd não mantêm o WSL vivo; é preciso uma janela aberta.
- O mundo continua carregado uma vez por processo: mudança de versão do jogo pede reinício do serviço.
- Não há parada forçada pela interface; um passo travado se resolve reiniciando o serviço.
