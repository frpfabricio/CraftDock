# Prompt para o GitHub Copilot — publicação do CraftDock

> **Como usar:** envie ao Copilot todos os arquivos do projeto (exceto `node_modules/`, `dist/`, `src-tauri/target/`, `release/`), junto com este arquivo. **Não envie a chave privada** `craftdock-keys/craftdock.key` pelo chat: ela deve ser colada diretamente em **GitHub → Settings → Secrets and variables → Actions**.
>
> O código já está pronto para distribuição pública: updater assinado (sem Authenticode/code signing por enquanto), licença MIT, avisos legais/privacidade, EULA explícito, checksums, SBOM, atestados de proveniência, site, workflows e receita Winget. Este prompt cobre apenas o lado de repositório/GitHub e a publicação.

---

## Contexto do projeto

- **App:** CraftDock — gerenciador local de servidores Minecraft para Windows (Tauri 2 + Rust + React/TypeScript/Vite).
- **Repositório:** `https://github.com/OWNER/craftdock` (o placeholder `OWNER` precisa ser substituído pelo usuário/organização real; o nome padrão do repositório é `craftdock`).
- **Branch padrão:** `main`.
- **Versão inicial:** `1.0.0` (definida em `package.json`, `src-tauri/Cargo.toml` e `src-tauri/tauri.conf.json`).
- **Chave de atualização:** já foi gerada fora do repositório. A chave **pública** já está embutida em `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`) e **não deve ser alterada**. A chave **privada** (`craftdock.key`) nunca deve ser commitada nem impressa em logs.
- **Code signing (Authenticode):** adiado de propósito. Não configure certificado nem altere o workflow para exigir assinatura Authenticode.

### Regras

1. Não mude comportamento, layout, textos de UI, backend ou formato de dados. Preserve `%APPDATA%\.craftdock` (`Servers`, `Backups`, `AutoBackups`, `meta.json`, `config.json`) e `CRAFTDOCK_HOME`.
2. Não peça, leia em voz alta, imprima nem faça commit da chave privada. Se precisar confirmar que os segredos existem, verifique apenas os **nomes** dos secrets.
3. Após substituir os placeholders, rode os testes; os testes de allowlist em `src-tauri/src/tests.rs` dependem da URL do projeto.
4. Não faça commit de `node_modules/`, `dist/`, `src-tauri/target/`, `release/`, `packaging/winget/generated/` nem de qualquer arquivo `.key`.

---

## Etapa A — Substituir os placeholders `OWNER`

Defina mentalmente:

- `OWNER` = conta ou organização do GitHub (ex.: `minhaorg`).
- `REPO` = `craftdock` (se o repositório tiver outro nome, troque `craftdock` por ele de forma consistente em todas as URLs e no regex do backend).

Substitua `github.com/OWNER/craftdock`, `OWNER/craftdock`, `OWNER.github.io/craftdock` e `__OWNER__` pelo valor real nos arquivos abaixo:

1. **`src/links.ts`** — `const REPO = "https://github.com/<OWNER>/<REPO>";` (as demais URLs derivam dessa constante).
2. **`src-tauri/tauri.conf.json`** — `plugins.updater.endpoints`:
   `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json`.
   **Não altere `plugins.updater.pubkey`.**
3. **`src-tauri/Cargo.toml`** — `repository = "https://github.com/<OWNER>/<REPO>"`.
4. **`src-tauri/src/util.rs`**:
   - `UA` (User-Agent): `CraftDock/<versão> (local Minecraft server manager; https://github.com/<OWNER>/<REPO>)`.
   - `URL_PROJECT_RE`: mantenha exatamente `^https://github\.com/<OWNER>/<REPO>(?:/(?:[A-Za-z0-9_.-]{1,64}))*$`. Se `OWNER` ou `REPO` contiverem caracteres especiais de regex (ex.: `.`), escape-os com `\`. Não permita outros donos/repositórios nem `http://`.
5. **`src-tauri/src/tests.rs`** — atualize **todas** as URLs de teste de allowlist (positivas e negativas) para refletirem `<OWNER>/<REPO>`. Mantenha os casos negativos (outro dono, repo parecido tipo `craftdock-evil`, `..`, query string, `http://`). Rode `cargo fmt --all`.
6. **`.github/ISSUE_TEMPLATE/config.yml`** — links de segurança, releases e privacidade.
7. **`package.json`** — `repository.url` e `homepage`.
8. **`README.md`** — badges (Build, Latest release, Website), links de download, `gh attestation verify ... -R <OWNER>/<REPO>` e menção a `OWNER` no layout. O badge do site deve apontar para `https://<OWNER>.github.io/<REPO>/` (ou para o domínio customizado, se houver).
9. **`site/index.html`** — todos os links `https://github.com/OWNER/craftdock...` (navbar, CTA, FAQ, rodapé). Opcionalmente torne `og:image` absoluto: `https://<OWNER>.github.io/<REPO>/screenshots/server-panel.png`. Mantenha os caminhos relativos de `styles.css`, `favicon.png`, `logo.png` e `screenshots/*.png` (o site funciona em subpasta do Pages). Não apague `site/screenshots/*.png`, `site/logo*.png`, `site/favicon.png` nem `site/.nojekyll` (este último deve continuar vazio).
10. **`SECURITY.md`, `PRIVACY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`** — links e instruções com `OWNER`.
11. **`docs/RELEASE.md`** — links de exemplo e checklist final (`gh attestation verify ... -R <OWNER>/<REPO>`).
12. **Winget:**
    - `packaging/winget/templates/locale.en-US.yaml.tmpl`: troque `__OWNER__` pelo dono real.
    - `scripts/winget-manifest.mjs`: troque o fallback `"OWNER"` pelo dono real (ou oriente a usar `--repo-owner`).
    - `packaging/winget/README.md`: atualize a instrução que menciona `OWNER`.
13. **`scripts/latest-json.mjs`** — comentários de exemplo (opcional, mas mantenha coerente).

### Verificação da Etapa A

```powershell
# Deve sobrar apenas este próprio arquivo de prompt (e textos genéricos de documentação, se houver):
git grep -n -E "github\.com/OWNER|OWNER/craftdock|OWNER\.github\.io|__OWNER__"
```

Se sobrar algo em código/configuração/site/workflow, corrija. Depois rode:

```powershell
npm ci
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --release --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --release
```

Todos devem passar (os testes de backend incluem os casos de allowlist de URL).

---

## Etapa B — Criar o repositório e configurar o GitHub

1. Crie o repositório **público** `<OWNER>/<REPO>` no GitHub **vazio** (sem README, sem `.gitignore`, sem licença) para permitir o push inicial sem conflitos. Se já existir, apenas use-o.
2. **Secrets** (o usuário deve fazer isto manualmente na interface do GitHub; não peça a chave no chat):
   - **Settings → Secrets and variables → Actions → New repository secret**
   - Nome: `TAURI_SIGNING_PRIVATE_KEY`
   - Valor: **todo o conteúdo** do arquivo `craftdock-keys/craftdock.key` (não o caminho, não o arquivo `.pub`).
   - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: só crie se a chave tiver senha; a chave atual não tem senha, então deixe o secret inexistente (o workflow passa string vazia e o Tauri assume senha vazia).
   - **Nunca** commite `craftdock.key`. Guarde um backup seguro fora do repositório: se a chave for perdida, quem já tem o CraftDock instalado não conseguirá validar atualizações futuras (seria preciso reinstalar com uma chave nova).
3. **Settings → Pages**: em *Build and deployment → Source*, selecione **GitHub Actions** (o workflow `.github/workflows/pages.yml` publica `site/`).
4. **Settings → Code security**: ative **Dependabot alerts**, **Dependabot security updates** e **Private vulnerability reporting**.
5. **Settings → Actions → General**: *Workflow permissions* com leitura/escrita é suficiente; os workflows já declaram as permissões mínimas (`contents: write`, `id-token: write`, `attestations: write` no release).
6. (Recomendado) Proteja a branch `main` exigindo o workflow **Build Windows installer** verde antes de merge; não é obrigatório para o primeiro push.
7. Em **Settings → General**, preencha Description, Website (`https://<OWNER>.github.io/<REPO>/`) e Topics (`minecraft`, `minecraft-server`, `tauri`, `rust`, `windows`, `paper`, `purpur`, `fabric`, `forge`, `neoforge`).

---

## Etapa C — Commit inicial e push

No diretório do projeto:

```powershell
git init -b main
git status --short
```

Confirme que **não** aparecem `node_modules/`, `dist/`, `src-tauri/target/`, `release/`, `packaging/winget/generated/`, `craftdock-keys/` nem arquivos `.key`. O `.gitignore` já cobre os diretórios de build.

```powershell
git add .
git commit -m "Initial public release: CraftDock 1.0.0"
git remote add origin https://github.com/<OWNER>/<REPO>.git
git push -u origin main
```

Se o repositório já tiver remoto/configuração, apenas faça commit e push para `main`.

Depois do push:

1. Abra **Actions** e acompanhe **Build Windows installer** (dispara em push para `main`/`master`, PRs e dispatch manual). Ele roda:
   `npm ci` → `npm audit --audit-level=high` → `cargo audit` → `cargo fmt --check` → `cargo clippy -D warnings` → `npm run build` → `cargo test --release` → `npm run tauri build` → `npm run test:e2e` (contra o exe construído) → upload de artefatos.
2. Acompanhe **Deploy website** (dispara quando `site/**` ou `pages.yml` muda, ou por dispatch manual). Verifique `https://<OWNER>.github.io/<REPO>/`.
3. Se `npm audit` ou `cargo audit` falharem, corrija atualizando dependências (não desative a auditoria). Se o E2E falhar, veja o log do passo e garanta que não há outro `CraftDock.exe` rodando no runner.

---

## Etapa D — Publicar a versão 1.0.0

1. Confirme que o CI da `main` está verde e que a versão `1.0.0` está igual em `package.json`, `src-tauri/Cargo.toml` e `src-tauri/tauri.conf.json`.
2. Crie e envie a tag:

   ```powershell
   git tag -a v1.0.0 -m "CraftDock 1.0.0"
   git push origin v1.0.0
   ```

   Alternativa: rode o workflow **Release Windows installer** manualmente informando `tag = v1.0.0` (a tag precisa existir).
3. O workflow `.github/workflows/release.yml` irá:
   - validar que a tag é `v1.0.0` e bate com `tauri.conf.json`;
   - rodar fmt, clippy, testes de backend;
   - construir com `--config src-tauri/tauri.release.conf.json` usando `TAURI_SIGNING_PRIVATE_KEY`, gerando o `.sig`;
   - rodar o E2E contra o executável;
   - gerar `latest.json`, `CraftDock_1.0.0_x64-portable.zip` (com `CraftDock.exe` + `WebView2Loader.dll`), `SHA256SUMS.txt` e `craftdock.spdx.json` (SBOM via Syft);
   - atestar proveniência de build (installer e ZIP) com `actions/attest-build-provenance`;
   - criar um **rascunho (draft)** de GitHub Release com todos os arquivos.
4. Verifique o rascunho da release em **Releases** (ou na aba do workflow):
   - `CraftDock_1.0.0_x64-setup.exe`
   - `CraftDock_1.0.0_x64-setup.exe.sig`
   - `CraftDock_1.0.0_x64-portable.zip`
   - `latest.json` (com `version: "1.0.0"`, `platforms.windows-x86_64.url` apontando para o instalador da tag `v1.0.0` e `signature` preenchida)
   - `SHA256SUMS.txt`
   - `craftdock.spdx.json`
5. Antes de publicar, faça a verificação manual possível (idealmente em VM Windows 10/11 limpa, conforme `docs/RELEASE.md`):
   - baixar o instalador do rascunho (logado no GitHub), instalar **sem admin**, conferir seletor de idioma PT/EN;
   - primeiro uso: onboarding, status do Java, download do Java portátil 21 (Temurin) sem admin;
   - criar um servidor Paper aceitando o EULA explicitamente, iniciar, conectar no cliente Minecraft e parar;
   - testar pelo menos um servidor modded (Fabric/Forge/NeoForge) e verificar que mods vão para `mods/` e plugins para `plugins/`;
   - **App settings → Updates → Check for updates** não deve travar nem gerar erro de rede fora do esperado (o endpoint ainda não está público enquanto a release for rascunho; o erro inline é esperado até publicar);
   - **App settings → Diagnostics → Copy diagnostics**;
   - calcular o SHA-256 do instalador baixado e comparar com `SHA256SUMS.txt`.
6. **Publique a release** (deixe como latest, não prerelease, não rascunho). Só depois de publicada o endpoint
   `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json` passa a funcionar.
7. Valide a release pública:

   ```powershell
   Invoke-WebRequest "https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json" | Select-Object -ExpandProperty Content
   Invoke-WebRequest "https://github.com/<OWNER>/<REPO>/releases/latest/download/SHA256SUMS.txt" | Select-Object -ExpandProperty Content
   # Com GitHub CLI instalado (winget install GitHub.cli):
   gh attestation verify .\CraftDock_1.0.0_x64-setup.exe -R <OWNER>/<REPO>
   gh attestation verify .\CraftDock_1.0.0_x64-portable.zip -R <OWNER>/<REPO>
   ```

   - Confira que `latest.json` contém a URL do instalador certo e a assinatura (base64 de uma linha).
   - O upload do `.sig` deve ter ido junto; sem ele o updater não valida a atualização.
   - Teste real de atualização (baixar, verificar assinatura, instalar e reiniciar mantendo `%APPDATA%\.craftdock`) exige uma segunda versão pública (ex.: `v1.0.1`): instale a 1.0.0, publique a 1.0.1 e use **Download and install** em App settings → Updates. Para a 1.0.0 basta confirmar que **Check for updates** responde “You are using the latest version.”.
8. O site em GitHub Pages deve estar no ar em `https://<OWNER>.github.io/<REPO>/`; se Pages ainda não estiver ativo, ative a origem **GitHub Actions** e rode o workflow **Deploy website** manualmente.

---

## Etapa E — Pós-release (opcional, mas recomendado)

### Winget (somente depois que a release pública estiver acessível)

```powershell
node scripts/winget-manifest.mjs --version 1.0.0 --sha256 <SHA256_DO_INSTALADOR_PUBLICADO> --out packaging/winget/generated
winget install Microsoft.WingetCreate
winget validate --manifest packaging\winget\generated
wingetcreate submit packaging\winget\generated
```

- Use o SHA-256 do instalador **publicado** (o mesmo de `SHA256SUMS.txt`), não o do build local.
- `packaging/winget/generated/` é ignorado pelo git; não faça commit dele.
- O identificador é `CraftDock.CraftDock`, instalador `nullsoft`, escopo `user`. Nunca envie o ZIP portátil para o Winget.

### Outras conferências

- [ ] `README.md`, badges e links do site abrem sem 404.
- [ ] `SECURITY.md` e o canal de vulnerabilidade privada estão ativos.
- [ ] Dependabot está abrindo PRs (npm, Cargo, GitHub Actions).
- [ ] Nenhum segredo (`craftdock.key`, `.env`, tokens) está no histórico do repositório.
- [ ] Usuários sem admin conseguem instalar e rodar; o aviso do SmartScreen é esperado até a adoção futura de code signing.

---

## Solução de problemas comuns

| Sintoma | Causa provável / correção |
| --- | --- |
| `latest.json` retorna 404 | Release ainda é rascunho/prerelease, ou o asset `latest.json` não foi anexado, ou a tag não é a release “Latest”. Publique a release correta. |
| Updater reclama de assinatura inválida | O secret `TAURI_SIGNING_PRIVATE_KEY` não corresponde à chave pública em `tauri.conf.json`, ou o `.sig` publicado não é do instalador publicado. Use o conteúdo completo de `craftdock.key`; nunca regenere a chave sem trocar também a pubkey e avisar os usuários. |
| Workflow de release falha em “Validate tag” | A tag (`v1.0.0`) não bate com `version` em `src-tauri/tauri.conf.json`. Atualize as três versões e crie a tag correta. |
| Página do GitHub Pages dá 404 | **Settings → Pages → Source** não está em **GitHub Actions**, ou o workflow `pages.yml` não rodou. Rode por dispatch manual. |
| `cargo test` falha nos testes de allowlist | `src-tauri/src/util.rs` (`URL_PROJECT_RE`/`UA`) e `src-tauri/src/tests.rs` ficaram com owners/repos diferentes ou regex sem escape. |
| `npm audit`/`cargo audit` falha no CI | Atualize as dependências vulneráveis (`npm audit fix`, `cargo update` pontual) e rode os testes; não remova a auditoria do workflow. |
| E2E falha no CI | Feche qualquer `CraftDock.exe` em execução; o teste usa `CRAFTDOCK_HOME` temporário e WebView2 via CDP. Veja o passo que falhou no log (a mensagem indica a checagem). |
| SmartScreen bloqueia o instalador | Esperado sem Authenticode; o usuário pode verificar `SHA256SUMS.txt` e os atestados de proveniência. Code signing ficou adiado. |

---

## Critérios de aceite

- [ ] Zero ocorrências de `github.com/OWNER`, `OWNER/craftdock`, `OWNER.github.io` ou `__OWNER__` em código, configuração, site, templates e workflows (exceto este arquivo de prompt).
- [ ] `npm audit --audit-level=high`, `cargo audit`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test --release`, `npm run build` e `npm run test:e2e` passam no CI.
- [ ] Push em `main` dispara build + Pages; site público abre com screenshots e links corretos.
- [ ] Release `v1.0.0` publicada (não rascunho) com installer, `.sig`, ZIP portátil, `latest.json`, `SHA256SUMS.txt` e `craftdock.spdx.json`.
- [ ] Atestados de proveniência verificáveis com `gh attestation verify`.
- [ ] Endpoint `releases/latest/download/latest.json` responde sem autenticação e contém a assinatura e a URL corretas.
- [ ] Nenhum segredo ou chave privada foi commitado ou exposto no chat/logs.
