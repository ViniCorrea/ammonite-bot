# AMMOnite (UI)

Interface web/desktop em React + TypeScript + Tailwind + Motion para acompanhar a frota do bot em tempo real. Por padrão abre em **português brasileiro** (com troca imediata para inglês em **Ajustes** ou pela paleta `Ctrl+K`).

## Como rodar

1. Garanta que o processo do bot esteja no ar com a flag `--ui` (escuta em `127.0.0.1:7878` por padrão). O jeito normal é o [serviço](../README.md#rodar-como-serviço-wsl), que sobe parado; à mão:

```bash
cargo run --release -- live --ui
```

2. Suba o servidor de desenvolvimento da interface (no WSL):

```bash
cd ui
npm install
npm run dev
```

3. Abra `http://localhost:5173` no navegador do Windows. O perfil padrão (`WSL`) aponta para `http://localhost:7878`.

### Bot em VM remota

Mantenha o bot escutando em loopback na VM e encaminhe a porta por SSH:

```bash
ssh -L 7878:localhost:7878 vm
```

Depois use o perfil `http://localhost:7878` (ou cadastre outro perfil em **Ajustes → Conexões**). Se o bot exigir `AMMONITE_UI_TOKEN`, preencha o campo **Token** no perfil.

Bot e interface precisam falar a mesma versão do protocolo (atualmente **9**); versões diferentes mostram a tela de incompatibilidade.

## Telas e controles

- **Precisa de atenção** (Frota): lista única de personagens desistidos, não encontrados, em reinício, terminados, travados (só metas fixadas) ou com 3+ reinícios na hora. Clicar abre o personagem; some quando não há nada.
- **Enquanto você esteve fora** (Frota): depois de 15 min ou mais sem a janela em foco, resume pontos, conquistas, ouro, vendas, níveis e disparos do circuit-breaker desde a última vez, até **Dispensar**. A memória fica neste navegador/app, por conexão.
- **HP, mochila e ouro** aparecem em cada cartão.
- **Cenas nos cartões** (Frota): cada cartão mostra, animado, o que o personagem está fazendo. As figuras vêm de `artifactsmmo.com/images`; sem elas aparece o ícone da atividade. O ajuste de movimento reduzido deixa a cena parada. Para ver todas sem o bot: `npm run dev` e `http://localhost:5173/?demo`.
- **Iniciar / Parar** (título, em qualquer tela, ou `Ctrl+K`): mostra Parado, Iniciando, Rodando ou Parando. Parar pede confirmação e termina o passo em curso de cada personagem. Com o bot parado os controles de direção ficam desligados. Sem conexão não há Start: confira se o WSL está aberto.
- **Planejador** (tecla `2`): ranking de conquistas com busca e filtros (todas, ativas, bloqueadas, fixadas) à esquerda; à direita, o inspetor com objetivos, fixações e pulos ativos. Permite fixar e pular (1 h ou até reiniciar o bot) por personagem, desafixar, remover pulos e **replanejar**.
- **Atividade** (tecla `3`): feed virtualizado ao vivo com passos, logs e conquistas, com busca, filtro por personagem (ou sistema), tipo de evento (todos, passos, logs, conquistas), opção **Somente erros** e rolagem automática que pausa ao explorar o histórico.
- **Saúde** (tecla `4`): painel de telemetria com tempo no ar, versões, estabilidade do supervisor por personagem, gráficos de cota de requisições (ações e dados) e latência da API, distribuição de erros da API (última hora e acumulado por código) e disparos recentes do circuit-breaker.
- **Detalhe do personagem**: abre ao clicar no cartão da Frota (ou `Enter`). Mostra objetivo, explicação, próximos passos, atividade, equipamento e habilidades, com os botões de pausar/retomar, pular o objetivo atual (1 h), fixar/desafixar e voltar ao automático. `↑`/`↓` troca de personagem; `Esc` volta à Frota.
  - Aba **Decisões**: as últimas 100 decisões do personagem. Mostra a cadeia de objetivos que a ação serve e a disputa (toda opção pontuada, com a escolhida). `←`/`→` ou clique na faixa inspeciona uma anterior; **Ao vivo** volta a seguir a mais nova.
- **Economia** (tecla `5`): ouro total e ao longo do tempo, vendas e compras, ordens abertas, negócios e seus motivos. Só leitura; ver o [README principal](../README.md#aba-economia-tecla-5).
- **Notificações** (em **Ajustes**, tecla `,`): chave geral, pedido de permissão do sistema/navegador, envio de teste e chaves por gatilho — **Personagem parado**, **Rajada de reinícios** (≥ 3/h), **Conquista obtida**, **Objetivo fixado travado** e **Conexão perdida** (> 30 s offline).
- **Menus de contexto** (botão direito): nos cartões da Frota e nas linhas do Planejador.
- **Paleta `Ctrl+K`**: com a conexão ao vivo, tem comandos para replanejar e, por personagem, pausar/retomar, voltar ao automático e desafixar (quando há fixação).

Os controles ficam desligados sem conexão ao vivo. Avisos de sucesso oferecem **Desfazer** quando há o que desfazer. Eles usam as rotas `POST /api/control/{pin,unpin,skip,unskip,pause,resume,auto,replan,start,stop}` (JSON, com `Authorization: Bearer` quando o perfil tem token). Defina `AMMONITE_UI_TOKEN` no bot: sem ele, qualquer processo local ou página numa origem permitida consegue comandá-lo. Corpos das rotas e persistência (`control.json`) estão no [README principal](../README.md#controles-do-planejador).

## Desktop no Windows (Tauri v2)

O empacotamento desktop (`ui/src-tauri/`) usa Tauri v2 e habilita barra de título sem moldura nativa com controles de janela, ícone na bandeja do sistema (a dica mostra quantos estão rodando, reiniciando ou precisando de atenção; clique esquerdo ou *Abrir AMMOnite* restaura a janela; *Sair* encerra o app), notificações nativas e a chave **Iniciar com o sistema** em **Ajustes**. O pacote Tauri fica fora do workspace Rust da raiz (`exclude = ["ui/src-tauri"]`), então `cargo test` no WSL não compila crates desktop.

### 1. Pré-requisitos únicos no Windows

- **Rust MSVC (`x86_64-pc-windows-msvc`)**: instale via `rustup-init.exe` em [rustup.rs](https://rustup.rs/) junto com o **Visual Studio C++ Build Tools** (selecione a carga de trabalho *Desenvolvimento para desktop com C++*).
- **Node.js LTS**: instale a versão LTS atual (inclui `npm`).
- **WebView2 Runtime**: já vem instalado no Windows 11 e na maioria dos sistemas Windows 10 atualizados. Confirme em *Configurações → Aplicativos → Aplicativos instalados* (*Microsoft Edge WebView2 Runtime*); se não estiver presente, instale o *Evergreen Bootstrapper* da Microsoft.

### 2. Onde clonar o repositório

Mantenha um clone nativo no disco do Windows (por exemplo, `C:\Users\<usuario>\src\ammonite`) em vez de rodar `cargo` e `npm` através de `\\wsl$` — compilar atravessando a ponte de arquivos do WSL é significativamente mais lento.

Mesmo rodando nativamente no Windows, o aplicativo conecta direto ao bot em execução no WSL em `http://localhost:7878` (perfil padrão `WSL`). Para um bot em VM remota, mantenha o encaminhamento SSH aberto (`ssh -L 7878:localhost:7878 vm`) e use `http://localhost:7878`.

### 3. Desenvolvimento e build dos instaladores

No PowerShell (ou Terminal do Windows), a partir da raiz do clone nativo:

```powershell
cd ui
npm install
npm run tauri dev
```

Para gerar o instalador de produção (**NSIS** `.exe`):

```powershell
cd ui
npm run tauri build
```

Os artefatos finais ficam em `ui/src-tauri/target/release/bundle/`.

## Publicar uma versão do app

Resumo; o guia completo (segurança, chave, recuperação) está em [`docs/seguranca-e-releases.md`](../docs/seguranca-e-releases.md).

O app instalado se atualiza sozinho a partir das [releases do GitHub](https://github.com/ViniCorrea/ammonite-bot/releases). Publicar é criar uma tag:

1. Suba `version` em `src-tauri/tauri.conf.json` e faça o commit no `master`.
2. `git tag vX.Y.Z && git push origin master vX.Y.Z` (a tag tem de ser `v` + a versão).

O workflow `release.yml` compila o instalador NSIS (sem a chave), assina num passo separado e publica `latest.json` junto, com o número do protocolo do bot.

- **Protocolo:** se a versão muda o protocolo, atualize e reinicie o bot antes. O app não instala sozinho uma versão que não fala com o bot; pelo botão, ele avisa.
- **Quando instala:** sozinho só na abertura (com a chave em **Ajustes → Atualizações** ligada), cada versão uma única vez. A verificação a cada 6 h só notifica.
- **Primeira vez:** a primeira versão com atualização automática é instalada à mão.
- **Chave de assinatura:** a privada fica nos segredos do environment `release` e no gerenciador de senhas. Perdê-la significa trocar a `pubkey` e reinstalar à mão uma vez.
- Um `npm run tauri build` local continua funcionando sem a chave.

## Modo demo (apenas desenvolvimento)

Para ver a tela com dados simulados sem conectar a um bot real (não entra no build de produção):

- `http://localhost:5173/?demo&tab=decisions` — abre a aba Decisões do primeiro personagem, com histórico inventado
- `http://localhost:5173/?demo` — frota completa com 5 personagens e histórico de 1 hora
- `&still` — desativa animações (útil para capturas de tela)
- `&bot=stopped|starting|stopping` — estado da frota (padrão: rodando)
- `&conn=stale|offline|incompatible` — simula aviso de dados desatualizados, tela offline ou versão incompatível
- `&ws=fleet|planner|activity|health|economy|settings` — abre direto em uma tela específica
- `&palette` — abre com a paleta `Ctrl+K` visível

## Captura de tela (WSL → Edge do Windows)

```bash
cd ui
./scripts/screenshot.sh "http://localhost:5173/?demo&still" /tmp/fleet.png
SIZE=1100,700 ./scripts/screenshot.sh "http://localhost:5173/?demo&still" /tmp/fleet-1100.png
```

## Testes, lint e build

```bash
cd ui
npm test           # suíte Vitest + Testing Library
npm run typecheck  # tsc -b (verifica também integridade dos dicionários pt-BR/en)
npm run lint       # eslint .
npm run build      # tsc -b && vite build
```

## Tipos do protocolo

Os tipos em `src/protocol/` são gerados automaticamente a partir da crate `protocol` via `ts-rs` — não edite à mão. Ao mudar mensagens do protocolo no Rust, regenere e valide na raiz do repositório:

```bash
UPDATE_BINDINGS=1 cargo test -p ammonite-protocol
```
