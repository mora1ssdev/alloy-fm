# ROADMAP — Alloy File Manager

Gestor de ficheiros minimalista em Rust para Linux/Wayland (CachyOS + Hyprland).
Princípio orientador: **performance > simplicidade > funcionalidade > estética**.
Cada funcionalidade tem de justificar o seu custo em CPU, RAM e complexidade.

- **Stack (decidida):** GTK4 + gtk-rs (sem libadwaita)
- **Runtime:** GLib main loop + GIO async + 2 threads de thumbnails (sem Tokio)
- **Estado:** M0–M7 concluídos; polimento e ideias futuras em aberto

---

## 1. Orçamentos de desempenho

| Métrica | Meta | Limite aceitável | Como medir |
|---|---|---|---|
| Arranque frio até janela utilizável | ≤ 300 ms | 500 ms | `hyperfine` + marcas `ALLOY_TRACE=1` |
| CPU em idle (sem interação) | ~0 % | 0,5 % | `pidstat` durante 60 s |
| RSS idle (lista, sem preview) | ≤ 55 MB | 75 MB | `/usr/bin/time -v`, `ps` |
| RSS com preview de 1 imagem | ≤ 75 MB | 100 MB | idem |
| Bloqueio da main thread por callback | < 5 ms | 20 ms | instrumentação + revisão |
| Scroll em diretório de 10k entradas | 60 fps | sem quedas visíveis | contador de frames |
| Thumbnail 256 px (PNG/JPEG) | ≤ 15 ms | 40 ms | contador interno |
| Cache RAM de thumbnails | 32 MB (LRU) | configurável | teste unitário |
| Cache disco de thumbnails | 256 MB | configurável | eviction por mtime |
| Threads | main + 2 thumbs | main + 4 | `ps -L` |
| Binário release (stripped) | ≤ 12 MB | 15 MB | `ls -lh target/release/alloy-fm` |

Diretório de 100k entradas é *stretch goal*: utilizável em < 1 s, sem carregar tudo de uma vez.

---

## 2. Decisões técnicas

- **GTK4 sem libadwaita:** integração nativa com GIO, temas, ícones, DnD, diálogos, trash, portal e Wayland; modelo event-driven com 0 % de CPU em idle.
- **GIO para tudo o que é ficheiros:** enumeração (`GtkDirectoryList`), cópia/movimento/trash/delete assíncronos, `FileMonitor`, abrir com aplicação predefinida.
- **Sem Tokio:** não há rede nem necessidade de runtime async; GLib + GIO async cobre o I/O e os thumbnails usam `std::thread`.
- **Decode de imagens:** gdk-pixbuf para raster (com decode escalado via `size-prepared`) e `resvg` para SVG. WebP requer `webp-pixbuf-loader` do sistema (fallback: crate `image` só para WebP).
- **Pipeline de listagem:** `GtkDirectoryList` → `GtkFilterListModel` → `GtkSortListModel` → `GtkMultiSelection` → `GtkListView` / `GtkGridView`.
- **Estado:** `Rc<AppState>`; lógica em módulos que não conhecem widgets; atalhos e menus mapeiam para `gio::Action`.
- **Regra de ouro:** nenhuma operação de ficheiros síncrona na main thread.
- **Segurança:** confirmação antes de apagar; trash por omissão; permanentemente só com confirmação reforçada; erros mostrados, nunca ignorados.

---

## 3. Fases

### M0 — Fundações
- [ ] `rustup default stable` (ou `rust` do pacman)
- [ ] `cargo init` com pacote `alloy-fm`
- [ ] `Cargo.toml` com gtk4, serde, toml, resvg, thiserror; dev: tempfile
- [ ] Perfil release: LTO, `codegen-units = 1`, `strip = "symbols"`
- [ ] Esqueleto de módulos + janela vazia
- [ ] `.desktop`, ícone SVG placeholder, README mínimo
- [ ] `ROADMAP.md` no repositório
- [ ] `cargo fmt` e `cargo clippy` limpos

**Pronto quando:** janela abre e fecha em Wayland puro, 0 % de CPU em idle, sem warnings.

### M1 — Navegação e vista
- [ ] Pathbar em breadcrumb + entrada de localização (`Ctrl+L`)
- [ ] Histórico: back/forward/up (`Backspace`, `Alt+Left`, `Alt+Right`, `Alt+Up`)
- [ ] `GtkDirectoryList` com filtro (ocultos) e ordenação (nome, tamanho, tipo, data; diretórios primeiro)
- [ ] `GtkListView` com ícone por tipo MIME, nome, tamanho e data
- [ ] Barra de estado (itens, seleção)
- [ ] Abrir ficheiros com a app predefinida (`Enter`, duplo clique)
- [ ] Navegar para subpastas / diretório pai
- [ ] `Ctrl+H`, `Ctrl+R`, `Home`/`End`, setas
- [ ] Argumento de linha de comando: `alloy-fm [PATH]`

**Pronto quando:** navegar num diretório de 10k ficheiros sem bloquear a UI, sem polling e com memória estável.

### M2 — Operações de ficheiros
- [ ] Multi-seleção (`Ctrl`/`Shift`), `Ctrl+A`, menu de contexto
- [ ] Copiar/cortar/colar (clipboard interno; opcional `text/uri-list` para interoperar)
- [ ] Mover
- [ ] Renomear (`F2`)
- [ ] Criar diretório/ficheiro (`Ctrl+Shift+N`)
- [ ] Apagar para trash com confirmação; permanente com `Shift+Delete` e confirmação reforçada
- [ ] Diálogo de conflitos: substituir / ignorar / renomear / cancelar (+ aplicar a todos)
- [ ] Progresso e cancelamento em operações longas
- [ ] Resumo de erros no fim; nada falha em silêncio

**Pronto quando:** testes de integração em `tempdir` passam; uma cópia de 1 GB é cancelável; a UI responde sempre.

### M3 — Pesquisa e informação
- [ ] `Ctrl+F`: pesquisa por nome na pasta atual (debounce 150 ms), `Esc` limpa
- [ ] Propriedades: nome, caminho, tipo, tamanho, data, permissões
- [ ] Erros de permissão com diálogo claro
- [ ] Estados vazios e caminhos inválidos tratados

**Pronto quando:** pesquisa em 10k entradas sem lag; permissões negadas não causam crash.

### M4 — Imagens: thumbnails, preview e viewer
- [ ] Serviço de thumbnails: fila prioritária, 2 workers, geração/cancelamento, apenas linhas visíveis
- [ ] Cache em RAM (LRU 32 MB) + cache em disco (256 MB, eviction preguiçosa)
- [ ] Thumbnails: PNG, JPG/JPEG, WebP, GIF, BMP, SVG
- [ ] Painel de preview do selecionado (imagem ou informação), `F3`
- [ ] Viewer: zoom (`+`/`-`/`Ctrl+scroll`), fit, pan, imagem seguinte/anterior, `Esc`
- [ ] GIF animado no viewer (adiado: o GIF mostra o primeiro frame)
- [ ] Limite de megapixels no decode; descartar preview ao navegar

**Pronto quando:** diretório com 1000 imagens sem exceder o cache; thumbs só para o visível; zoom fluido; sem picos acima do limite.

### M5 — Configuração e tema
- [ ] Config TOML em `$XDG_CONFIG_HOME/alloy/config.toml`; defaults se ausente/corrompida (nunca crash)
- [ ] Tema `system`/`light`/`dark`; tamanho de ícones; lista/grelha; thumbs on/off; limites de cache; `start_dir`; abertura; `delete_mode`
- [ ] `GtkGridView` a partilhar o mesmo modelo da lista
- [ ] Persistir toggles de runtime (ocultos, vista, ordenação)

**Pronto quando:** round-trip de config testado; todas as opções aplicadas; nenhum ficheiro extra criado.

### M6 — Otimização e monitorização
- [ ] `gio::FileMonitor` no diretório atual + debounce de 250 ms
- [ ] Cancelamento de trabalho obsoleto ao navegar
- [ ] Medir: arranque, RSS, CPU idle, thumbnails; registar em `PERFORMANCE.md`
- [ ] Revisão de alocações e retenção de texturas
- [ ] Testar HiDPI e Wayland puro (`GDK_BACKEND=wayland`)

**Pronto quando:** orçamentos cumpridos e medidos, 0 % de CPU em idle, sem leaks em uso prolongado.

### M7 — Empacotamento e qualidade
- [ ] `install.sh`, `.desktop` final (`MimeType=inode/directory`) e ícone
- [ ] README: dependências no CachyOS, build, configuração, atalhos, Hyprland
- [ ] Instruções `xdg-mime` + keybind de exemplo no Hyprland
- [ ] (Opcional) serviço D-Bus `org.freedesktop.FileManager1` via GIO
- [ ] Testes verdes, `clippy -D warnings`, `fmt --check`
- [ ] Release build + verificação de tamanho

**Pronto quando:** `./install.sh` e abrir uma pasta a partir do Hyprland funciona.

---

## 4. Não-objetivos (deliberados)

Tabs, split view, plugins, suporte a archives, terminal embutido, thumbnails de vídeo/PDF, busca recursiva, suporte X11, bookmarks/tags, sincronização cloud, renomeação em massa, temas ou ícones próprios.

---

## 5. Testes

- **Unitários:** ordenação natural, histórico, LRU, round-trip de config, filtro de ocultos, formatação de tamanhos, chave de cache.
- **Integração (`tempfile`):** copiar/mover/renomear/criar/apagar, conflitos, permissões, symlinks.
- **Manual/perf:** `scripts/measure.sh` documentado (arranque, RSS, CPU idle).

---

## 6. Riscos e mitigações

| Risco | Mitigação |
|---|---|
| Piso de RSS do GTK | Sem libadwaita, views lazy, caches limitadas, preview desligável |
| WebP sem loader | `webp-pixbuf-loader` ou crate `image` só para WebP |
| Thread-safety do gdk-pixbuf | Decode no worker; passar apenas bytes RGBA (`Vec<u8>`) à main thread |
| Diretórios enormes | `GtkDirectoryList` incremental; evitar stats extra |
| Wayland sem X11 | Testar com `GDK_BACKEND=wayland`; nunca depender de XWayland |
| Operações destrutivas | Confirmação, trash por omissão, resumo de erros |
