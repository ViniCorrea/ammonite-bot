# ADR-0020: Bot como servidor da interface (crate `protocol`, snapshot + eventos por WebSocket)

- **Status:** Aceito
- **Data:** 2026-11-29
- **Relacionado:** spec `2026-11-28-desktop-ui-design`; ADR-0004 (I/O-bound, CPU livre), ADR-0009 (coordenação), ADR-0013 (camadas incrementais)
- **Implementação:** 🟡 Parcial. Feito: `protocol/` (tipos + bindings em `ui/src/protocol/`), `src/telemetry/`, `src/server/mod.rs` (`GET /api/health`, `GET /api/snapshot`, `GET /api/ws`), `live --ui`, `examples/ui_watch.rs`. Falta: comandos HTTP e persistência do controle; o frontend e o empacotamento desktop.

## Contexto

O bot roda 5 personagens 24/7 e a única janela para ele era `logs/live.log`: texto sem estrutura, sem o porquê das escolhas do planner. Queremos uma interface gráfica que mostre o estado em tempo real e, depois, permita guiar o planner.

Restrições que decidem a forma:

- O bot roda no WSL (talvez numa VM na nuvem depois) e a interface no Windows: são processos em máquinas ou sistemas diferentes.
- Uma versão web deve ser possível depois sem refatorar.
- A interface não pode atrasar nem desestabilizar o bot: com ela desligada o comportamento é o mesmo, e um cliente lento ou ausente nunca bloqueia o laço de um personagem.

## Decisão

1. **O bot é o servidor; a interface é um cliente de rede.** Um servidor axum embutido no processo, no runtime tokio existente, ligado só com `live --ui[=IP:porta]` ou `ARTIFACTSMMO_UI_ADDR` (padrão `127.0.0.1:7878`; só IP literal, nome de host não é resolvido). Se a configuração ou o bind falhar, só a interface fica desligada; o bot segue. Já um argumento de `live` que não seja contagem de ticks nem `--ui[=…]` é erro de boot, assim como uma porta (≥ 1024) ou um endereço logo depois de um `--ui` sem `=` (ambíguo: `live --ui 50` continua sendo 50 ticks).

2. **Crate `protocol` com os tipos do fio** (serde + `ts-rs`, sem lógica e sem tokio). Os tipos TypeScript são gerados em `ui/src/protocol/` e commitados; um teste falha se divergirem (`UPDATE_BINDINGS=1 cargo test -p artifactsmmo-protocol` regenera). Inteiros no fio são `i32`/`u32`/`f64` (nada de `bigint`), instantes são texto ISO-8601, uniões são discriminadas por tag, e `PROTOCOL_VERSION` vai no `Hello`.

3. **Stream por WebSocket: snapshot + eventos sequenciados.** `GET /api/ws` envia `Hello`, depois `Snapshot` (com o `seq` atual), depois os `Event`s. A única mensagem do cliente é `{"type":"Resync"}`, que pede um snapshot novo. Cliente que fica para trás (`Lagged`) também recebe um snapshot novo. `GET /api/snapshot` devolve o mesmo snapshot por HTTP (depuração) e `GET /api/health` serve de liveness.

4. **Comandos irão por HTTP** (`POST`), separados do stream: têm requisição, resposta e erro próprios. *Decidido, ainda não construído:* hoje o servidor é somente leitura e o CORS só libera `GET`.

5. **Telemetria que nunca bloqueia o produtor.** Estado materializado, anel de eventos recentes (20 mil; só atividade: passos, logs e conquistas, pois os eventos de estado já estão no snapshot e só empurrariam a atividade para fora, então os `seq` do anel têm buracos) e `broadcast` (capacidade 1024, com todos os eventos) sob um `Mutex` std curto, o que torna snapshot + inscrição atômicos (sem buraco nem repetição de `seq`). Com a interface desligada, o handle é um no-op.

6. **Frontend pronto para web.** Todo dado (e, depois, todo comando) passa por `fetch`/`WebSocket`; nada de estado ou lógica do bot atrás do `invoke` do Tauri. A pilha escolhida para as próximas etapas é Tauri v2 + React + TypeScript, com `ui/src-tauri` fora do workspace cargo.

### Segurança

Qualquer página aberta no navegador alcança `localhost`, e CORS não protege WebSocket. Por isso:

- **Loopback por padrão.** Bind fora de loopback sem `ARTIFACTSMMO_UI_TOKEN` é recusado.
- **Token** (obrigatório fora de loopback; quando definido, vale também em loopback): `Authorization: Bearer` no snapshot e `?token=` no WebSocket, porque o navegador não define headers no handshake. O custo é o token aparecer na URL; por isso a URL nunca é logada. A comparação é de tempo constante no conteúdo. `/api/health` não exige token.
- **Guarda em todas as rotas:** `Origin` fora da lista (Vite, Tauri e `ARTIFACTSMMO_UI_ORIGINS`, casamento exato) recebe 403; sem `Origin`, `Sec-Fetch-Site` `cross-site`/`same-site` recebe 403; com bind em loopback, `Host` que não seja nome de loopback recebe 403 (DNS rebinding). Clientes sem `Origin` e sem `Sec-Fetch-Site` (curl, `ui_watch`) passam.
- **Porta de clones:** clonar o estado segura o lock dos produtores, então há no máximo um clone a cada 200 ms no servidor inteiro, e no máximo um resync por segundo por sessão.
- **Teto de 8 sessões** WebSocket (a nona recebe 503). Mensagem do cliente limitada a 4 KiB; ping a cada 20 s; envio parado por mais de 10 s derruba a sessão.

O tráfego não é cifrado (HTTP/WS puro). Para uma VM remota, o caminho previsto é um túnel SSH (`ssh -L 7878:localhost:7878 vm`), não expor a porta.

## Alternativas consideradas

- **Interface no mesmo processo do bot** (janela aberta pelo próprio binário): rejeitada. O bot roda no WSL ou numa VM e a interface no Windows; fechar a janela não pode parar o bot; e a versão web exigiria refazer a fronteira.
- **Dioxus** (Rust em webview, compartilha os tipos sem geração de código): rejeitada. Mais novo e com versões que quebram compatibilidade; o ecossistema React é mais maduro para o acabamento pretendido. O custo aceito é escrever a interface em TypeScript e gerar os tipos.
- **Toolkits nativos de GPU** (egui, iced, Slint): rejeitados pelo visual pretendido e por não oferecerem um bom caminho para a web.
- **Lógica ou estado do bot via `invoke` do Tauri:** rejeitada, pois só existe dentro do Tauri e fecharia o caminho web.

## Consequências

**Positivas:**
- Bot e interface evoluem, reiniciam e rodam em lugares separados; vários clientes simultâneos funcionam.
- Mudança de tipo no Rust quebra o teste de bindings e, depois, o typecheck da interface, em vez de falhar em execução.
- A versão web é o mesmo frontend servido de outro lugar.

**Negativas / trade-offs:**
- Há uma superfície de rede para manter segura, que não existia antes.
- Passo de geração de código e arquivos gerados no repositório.
- O snapshot é um frame único que inclui o anel inteiro: com o anel cheio pode passar de 16 MiB, o limite padrão de frame do tungstenite. Clientes Rust precisam elevar o limite (o `ui_watch` usa 64 MiB). Se pesar, as saídas são limitar os eventos recentes no snapshot ou paginá-los.
- O histórico vive só em memória: reiniciar o bot o perde.
- Cada sessão serializa cada evento de novo (marcado com `// PERF:`), irrelevante com um ou dois clientes.
