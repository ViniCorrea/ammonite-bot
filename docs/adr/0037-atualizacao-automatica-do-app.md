# ADR-0037: O app Windows se atualiza por releases assinadas do GitHub

- **Status:** Aceito
- **Data:** 2026-12-06
- **Relacionado:** ADR-0021 (bot como serviço), ADR-0020 (protocolo entre bot e interface), ADR-0036 (nome)
- **Implementação:** ✅ Completa e conferida ao vivo: 0.2.0 instalada à mão, 0.2.1 instalada sozinha pelo app. Guia: [seguranca-e-releases.md](../seguranca-e-releases.md).

## Contexto

Atualizar o app era puxar o código no Windows, compilar e rodar o instalador à mão. O repositório ficou público, o que permite baixar releases sem token. Bot e app só conversam se tiverem o mesmo `PROTOCOL_VERSION`.

## Decisão

1. **Atualizador oficial do Tauri v2 com GitHub Releases.** A tag `v*` dispara um workflow que compila o instalador NSIS, assina e publica o instalador, a assinatura e um `latest.json`.
2. **O `latest.json` traz o `protocol`** da versão. O app compara com o protocolo do bot conectado: só instala sozinho quando são iguais; do contrário avisa e pede confirmação. A tela de versão incompatível oferece a instalação quando a release nova resolve.
3. **Instala sozinho só na abertura** (chave em Ajustes, ligada por padrão), **uma vez por versão**. A verificação a cada 6 h só notifica.
4. **A chave privada só existe no passo que assina**, num ambiente do GitHub restrito a tags `v*`. O build, que roda código de todas as dependências, não a vê. A chave pública fica no app, com `requireSignedVersion` (um manifesto adulterado não troca o número da versão de um instalador antigo).
5. Só o instalador NSIS é publicado; sem cache, sem action de terceiros e com tudo fixado por SHA no workflow de release.

## Alternativas

- **Só avisar de versão nova (abrir a página de download):** sem chave de assinatura, mas não é atualização automática.
- **Um script local que compila e instala:** o mais barato, mas sem botão de verificar, só numa máquina preparada para compilar.
- **Escrever o próprio atualizador:** repetiria a verificação de assinatura e a troca do executável, que o plugin já faz.
- **Microsoft Store ou winget:** exigem publicação e revisão; demais para o estágio do projeto.
- **`tauri-action`:** uma action de terceiros com acesso à chave; o workflow próprio é curto.

## Consequências

- Há uma chave a proteger e a guardar: perdê-la obriga uma reinstalação manual com uma chave pública nova.
- Mudar o protocolo exige ordem: bot primeiro, depois a release do app.
- O instalador não tem certificado de código da Microsoft; o Windows pode avisar na primeira instalação.
- O job de release não roda testes: confira o CI antes de marcar a versão.
- Apps já instalados só enxergam versões mais novas que a deles; não há volta (rollback) pela interface.
