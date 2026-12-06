# Segurança do repositório, releases e atualização do app

Como o repositório público se protege, como uma versão do app Windows é publicada e como o app instalado se atualiza sozinho. O *porquê* das escolhas está no [ADR-0037](adr/0037-atualizacao-automatica-do-app.md); este texto é o *como*.

## Visão geral

```
 você ──push──▶ master ──▶ CI (clippy, testes, build da UI, build do app Windows)
   │                         CodeQL · Dependabot · secret scanning
   │
   └──tag vX.Y.Z──▶ Release (ambiente `release`, só tags v*)
                      1. confere tag = versão
                      2. compila o instalador (SEM a chave)
                      3. assina o instalador (SÓ aqui a chave existe)
                      4. publica instalador + .sig + latest.json
                                   │
 app instalado ◀──latest.json──────┘   (ao abrir, e a cada 6 h)
   └─ baixa, confere a assinatura com a chave pública embutida, instala, reabre
```

## 1. O que protege o repositório público

Parte vive em arquivos; parte são **configurações do GitHub**, que não aparecem no código. Se o repositório for recriado, as duas precisam ser refeitas.

| Camada | O que faz | Onde está |
|---|---|---|
| Secret scanning + push protection | Avisa/bloqueia a chave de API conhecida num push | Configuração do GitHub |
| Alertas e correções do Dependabot | Avisa de dependência vulnerável e abre o PR de correção | Configuração do GitHub |
| Atualizações semanais | PRs agrupados (minor e patch juntos, major separado) para Rust, app Windows, npm e Actions; espera 7 dias antes de adotar uma versão nova | `.github/dependabot.yml` |
| CodeQL | Análise estática semanal e em cada push (Actions, JS/TS, Rust) | Configuração do GitHub ("default setup") |
| Actions fixadas por SHA | Uma action não muda por baixo; só as do GitHub e `Swatinem/rust-cache` são permitidas | `ci.yml`, `release.yml` + configuração do GitHub |
| Ruleset `protect-master` | Bloqueia force-push e apagar o `master`; push direto continua livre | Configuração do GitHub |
| Relato privado de vulnerabilidade | Quem achar uma falha avisa sem abrir issue pública | `SECURITY.md` + configuração do GitHub |
| `.gitignore` | `.env` e `.env.*` nunca sobem (só `.env.example`) | `.gitignore` |
| Fixtures sem dados de terceiros | Nomes de outros jogadores trocados por `OtherPlayerA/B` | `tests/fixtures/` |
| Licença | MIT | `LICENSE` |

Refazer as configurações do GitHub (`R=dono/repositorio`):

```bash
gh api -X PUT repos/$R/vulnerability-alerts
gh api -X PUT repos/$R/automated-security-fixes
gh api -X PUT repos/$R/private-vulnerability-reporting
echo '{"security_and_analysis":{"secret_scanning":{"status":"enabled"},"secret_scanning_push_protection":{"status":"enabled"}}}' | gh api -X PATCH repos/$R --input -
echo '{"name":"protect-master","target":"branch","enforcement":"active","conditions":{"ref_name":{"include":["~DEFAULT_BRANCH"],"exclude":[]}},"rules":[{"type":"deletion"},{"type":"non_fast_forward"}]}' | gh api -X POST repos/$R/rulesets --input -
echo '{"enabled":true,"allowed_actions":"selected","sha_pinning_required":true}' | gh api -X PUT repos/$R/actions/permissions --input -
echo '{"github_owned_allowed":true,"verified_allowed":false,"patterns_allowed":["Swatinem/rust-cache@*"]}' | gh api -X PUT repos/$R/actions/permissions/selected-actions --input -
echo '{"state":"configured","query_suite":"default"}' | gh api -X PATCH repos/$R/code-scanning/default-setup --input -
```

### Rotina com o Dependabot

- **Uma action nova no CI** precisa de SHA completo (`uses: dono/acao@<sha> # vX.Y.Z`) **e** entrada na lista de permitidas, senão a execução falha.
- **PR do Dependabot:** o CI roda nele. Verde → pode entrar; ordem importa quando um depende de outro (o `jest-dom` 8 pede o `vitest` 5, então o `vitest` entra primeiro). Um major que quebra o CI (ex.: TypeScript 7) fica aberto até a migração.
- **Alerta sem PR:** o Dependabot às vezes não consegue subir a versão sozinho (foi o caso do `rustls`). Atualize à mão com `cargo update -p <crate> --precise <versão>`, rode os testes e faça o commit.
- **Alerta do CodeQL:** leia antes de descartar. Os dois alertas de "texto claro" em `src/main.rs` são um teste que chama `127.0.0.1`.

## 2. O CI

`.github/workflows/ci.yml`, em cada push no `master`, cada pull request e sob demanda:

| Job | Roda |
|---|---|
| `rust` | `cargo clippy --locked --all-targets -- -D warnings` e `cargo test --locked` |
| `ui` | `npm ci`, typecheck, lint, testes, `node --test scripts/release-manifest.test.mjs`, build (Node da versão em `ui/.nvmrc`) |
| `windows-app` | `npm run build` da UI e `cargo build --locked` do app Tauri num runner Windows (não gera instalador) |

Tags **não** disparam o CI comum: antes de marcar uma versão, confira que o último commit do `master` está verde.

## 3. Publicar uma versão do app

1. Suba `version` em `ui/src-tauri/tauri.conf.json`, faça o commit e o push no `master`.
2. Espere o CI ficar verde (o job de release **não roda testes**).
3. Crie e envie a tag, que tem de ser `v` + a versão:

   ```bash
   git tag -a v0.2.2 -m v0.2.2 && git push origin v0.2.2
   ```

4. Acompanhe: `gh run watch $(gh run list --workflow release.yml --limit 1 --json databaseId -q '.[0].databaseId')`.

O workflow `.github/workflows/release.yml`, no ambiente `release` (que só aceita tags `v*`):

1. `node scripts/release-manifest.mjs check <tag>`: falha se a tag não bate com a versão do `tauri.conf.json`.
2. `npm ci` e `npm run tauri build`: gera `AMMOnite_<versão>_x64-setup.exe`. **Sem acesso à chave.** Esse passo roda o vite e o código de build de todas as dependências.
3. `tauri signer sign --app-version <versão>`: o único passo com `TAURI_SIGNING_PRIVATE_KEY` e a senha. A versão entra no comentário assinado da assinatura.
4. `node scripts/release-manifest.mjs write <tag>`: grava `latest.json` com `version`, `protocol` (lido de `protocol/src/lib.rs`), `pub_date`, e a URL e a assinatura do instalador. Falha se faltar o instalador ou a `.sig`.
5. `gh release create`: publica os três arquivos de uma vez.

Se a publicação falhar no meio e a release ficar incompleta, **todos os apps instalados passam a mostrar erro ao verificar**. Conserto: `gh release delete vX.Y.Z --yes` (a tag fica) e depois `gh run rerun <id>`.

## 4. Como o app se atualiza

O app consulta `https://github.com/ViniCorrea/ammonite-bot/releases/latest/download/latest.json`. Se há versão mais nova, baixa o instalador, confere a assinatura com a **chave pública embutida no app** (`pubkey` em `tauri.conf.json`) e a versão assinada (`requireSignedVersion`), e o instala em modo "passivo" (janelinha de progresso, sem perguntas). No Windows o app fecha e o instalador o reabre.

### Quando ele instala sozinho

| Situação | O que acontece |
|---|---|
| Ao abrir, chave **Instalar atualizações automaticamente** ligada, bot conectado com o **mesmo protocolo** da release | Instala |
| Protocolo diferente, ou o bot não respondeu em 15 s (WSL ainda subindo, bot desligado) | Só notifica; instala pelo botão |
| Versão que já foi tentada antes | Não tenta de novo sozinho (evita reiniciar em laço se a instalação não "pegar") |
| Verificação periódica (a cada 6 h) | Só notifica, uma vez por versão; o app nunca reinicia no meio do uso |
| Chave desligada | Só notifica |

**Por que o protocolo:** app e bot só conversam se tiverem o mesmo `PROTOCOL_VERSION`. Se uma versão muda o protocolo, **atualize e reinicie o bot primeiro** (o `latest.json` traz o número); o app antigo mostra "versão incompatível" até lá, e essa tela passa a oferecer o botão de instalar quando a release nova bate com o bot.

### Em Ajustes → Atualizações

Versão do app e do bot, última verificação, a chave de instalação automática, **Verificar agora**, a versão disponível com **Instalar e reiniciar**, o progresso e os erros. Se o protocolo difere ou é desconhecido, o botão pede confirmação (**Instalar mesmo assim**). A seção só existe no app instalado, não no navegador.

### O que fica no computador

Só a tentativa já feita, em `localStorage` do app (`ammonite.update.attempted`), e a preferência automática. Um erro de rede ou "nenhuma release ainda" aparece só nesta seção; o resto do app segue normal.

## 5. A chave de assinatura

- **Gerar** (uma vez, com senha): `cd ui && npm run tauri signer generate -- -w ~/.tauri/ammonite.key`. A pública (`.key.pub`) vai no `tauri.conf.json`; a privada **nunca** é commitada.
- **Guardar:** no ambiente `release` do GitHub (`TAURI_SIGNING_PRIVATE_KEY` e `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) **e** uma cópia, com a senha, num gerenciador de senhas.
- **Perder ou trocar:** os apps instalados só confiam na chave pública que trazem. Com outra chave, é preciso instalar uma versão nova **à mão** uma vez.
- **Primeira instalação:** à mão, pelo `.exe` da release. O Windows pode avisar "editor desconhecido": o instalador não tem certificado de assinatura de código da Microsoft, só a assinatura do atualizador.
- **Reforço opcional:** em Settings → Environments → release, exigir um revisor aprovando cada execução, para uma tag enviada por engano não publicar nada.

## 6. Verificações úteis

```bash
# o que o app vai enxergar
curl -sL https://github.com/ViniCorrea/ammonite-bot/releases/latest/download/latest.json
# a release tem os três arquivos?
gh release view vX.Y.Z --json assets -q '.assets[].name'
# alertas abertos
gh api "repos/ViniCorrea/ammonite-bot/dependabot/alerts?state=open" --jq length
gh api "repos/ViniCorrea/ammonite-bot/code-scanning/alerts?state=open" --jq length
```

Um `npm run tauri build` local continua funcionando sem a chave e gera `AMMOnite_<versão>_x64-setup.exe`. Um app compilado localmente com versão **menor** que a última release é substituído por ela na próxima abertura.

## 7. Limites conhecidos

- A instalação automática só acontece ao abrir o app; com o app iniciando junto com o Windows antes do WSL, ela raramente ocorre sozinha (você recebe a notificação).
- O job de release não roda testes nem espera o CI.
- Uma tag de teste (`v1.0.0-rc`) seria publicada como release normal; não há canal beta.
- Só Windows x64.
