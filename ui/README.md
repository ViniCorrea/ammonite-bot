# Artifacts Control (UI)

Interface web/desktop em React + TypeScript + Tailwind + Motion para acompanhar a frota do bot em tempo real. Por padrão abre em **português brasileiro** (com troca imediata para inglês em **Ajustes** ou pela paleta `Ctrl+K`).

## Como rodar

1. Garanta que o bot esteja rodando com a flag `--ui` (escuta em `127.0.0.1:7878` por padrão):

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

Depois use o perfil `http://localhost:7878` (ou cadastre outro perfil em **Ajustes → Conexões**). Se o bot exigir `ARTIFACTSMMO_UI_TOKEN`, preencha o campo **Token** no perfil.

## Modo demo (apenas desenvolvimento)

Para ver a tela com dados simulados sem conectar a um bot real (não entra no build de produção):

- `http://localhost:5173/?demo` — frota completa com 5 personagens e histórico de 1 hora
- `&still` — desativa animações (útil para capturas de tela)
- `&conn=stale|offline|incompatible` — simula aviso de dados desatualizados, tela offline ou versão incompatível
- `&ws=fleet|planner|activity|health|settings` — abre direto em uma tela específica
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
UPDATE_BINDINGS=1 cargo test -p artifactsmmo-protocol
```
