use super::config::now_secs;
use std::fs;
use std::path::Path;

pub(super) fn seed_welcome_vault(vault_dir: &Path, vault_name: &str) -> Result<(), String> {
    let meta_dir = vault_dir.join(".riddlenote");
    let attachments_dir = vault_dir.join("attachments");
    fs::create_dir_all(&meta_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&attachments_dir).map_err(|e| e.to_string())?;

    let meta = serde_json::json!({
        "name": vault_name,
        "createdAt": now_secs(),
        "schemaVersion": 1
    });
    fs::write(
        meta_dir.join("vault.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .map_err(|e| e.to_string())?;

    let welcome_md = format!(
        r#"---
title: Welcome to {vault_name}
tags: [riddlenote, getting-started]
---

# Welcome to {vault_name}

RiddleNote is a local-first, cross-platform workspace with live **HTML/JS**, **SVG**, **Math**, **Media**, and **Custom Element** embeddings.

> [!tip] Quick Navigation
> Click any wikilink like [[Architecture Notes]] to open or create it, or switch between **Edit**, **Split**, and **Preview** in the toolbar.

## Inline Math & Equations

Euler's identity $e^{{i\pi}} + 1 = 0$ renders inline, and block equations work too:

$$
\mathcal{{L}}(\theta) = -\sum_{{i=1}}^{{N}} y_i \log(\hat{{y}}_i)
$$

## Embedded HTML with JS

![[attachments/demo-chart.html]]

## Embedded SVG

![[attachments/diagram.svg]]

## Custom Plugin Element

```rn-component:callout-card
title: Custom Element Syntax
badge: Plugin API
body: Plugins can register custom elements rendered directly inside Markdown notes with persistent theme variables.
```
"#
    );

    let arch_md = r#"# Architecture Notes

- Local-first storage scoped to the active vault
- Stable `.rn-*` DOM & CSS cascade layers (`base < plugin < theme < user`)
- Upcoming: SQLite FTS5 indexing, `sql:` / `js:` blocks, and `iroh` P2P sync
"#;

    let demo_html = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  body {
    margin: 0;
    padding: 14px;
    font-family: ui-sans-serif, system-ui, sans-serif;
    background: #faf8f5;
    color: #1c1917;
  }
  .row { display: flex; align-items: center; justify-content: space-between; margin-bottom: 10px; }
  .bars { display: flex; gap: 8px; align-items: flex-end; height: 90px; }
  .bar { flex: 1; background: #1c1917; border-radius: 3px 3px 0 0; transition: height 200ms ease; }
  button {
    border: 1px solid #d6d3d1;
    background: #fff;
    padding: 4px 10px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
  }
</style>
</head>
<body>
  <div class="row">
    <strong>Interactive HTML + JS Embed</strong>
    <button id="shuffle">Randomize</button>
  </div>
  <div class="bars" id="bars"></div>
  <script>
    const bars = document.getElementById("bars");
    function render() {
      bars.innerHTML = "";
      for (let i = 0; i < 8; i++) {
        const d = document.createElement("div");
        d.className = "bar";
        d.style.height = (20 + Math.floor(Math.random() * 70)) + "px";
        bars.appendChild(d);
      }
    }
    document.getElementById("shuffle").addEventListener("click", render);
    render();
  </script>
</body>
</html>
"#;

    let demo_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 420 110" width="100%" height="110">
  <rect x="1" y="1" width="418" height="108" rx="6" fill="#faf8f5" stroke="#d6d3d1" />
  <rect x="24" y="30" width="104" height="48" rx="4" fill="#ffffff" stroke="#1c1917" />
  <text x="76" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#1c1917">Markdown</text>
  <line x1="128" y1="54" x2="158" y2="54" stroke="#1c1917" stroke-width="1.5" />
  <rect x="158" y="30" width="104" height="48" rx="4" fill="#ffffff" stroke="#1c1917" />
  <text x="210" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#1c1917">SQLite Index</text>
  <line x1="262" y1="54" x2="292" y2="54" stroke="#1c1917" stroke-width="1.5" />
  <rect x="292" y="30" width="104" height="48" rx="4" fill="#1c1917" />
  <text x="344" y="59" text-anchor="middle" font-family="monospace" font-size="12" fill="#faf8f5">Iroh P2P</text>
</svg>
"##;

    let demo_md = r#"---
title: RiddleNote Interactive Demo
tags: [demo, markdown, sandbox]
author: RiddleNote
---

# RiddleNote Editing Demo

Edit anywhere in live preview mode — press Ctrl+E to toggle Edit / Preview, or Ctrl+, to open Settings.

## Text, Links & Code

Write **bold**, *italic*, and `inline code` alongside [[Welcome]] wikilinks.

```ts
function greet(name: string): string {
  return `Hello from ${name}!`;
}
```

## Lists, Checklists & Sub-Items

- Bullet item aligned cleanly
- [ ] Unchecked checklist item
- [x] Completed checklist item
- [*] Highlighted star task
1. Ordered parent item
    1. Nested ordered item
    - Nested bullet inside ordered list
    - [*] Nested star task

## Callouts (Arrow Navigation & Enter Exit)

Move down with ArrowDown from this line into the callout below, and press Enter on an empty > line inside to exit cleanly:

> [!note] Keyboard Navigation
> Cursor ArrowDown and ArrowUp step inside rendered blocks instead of skipping over them.
> Press Enter on an empty > line to exit out of the callout.

> [!tip] Callout Variants
> Try changing [!tip] to [!warning] or [!info] while editing inside.

---

## Math Equations

Inline math like $x$, $E = mc^2$, and $\alpha + \beta = \gamma$ renders right inside sentences, while $$ m_i = \frac{x_i}{\sum_j x_j} $$ renders as display block math.

- List item with inline math $a^2 + b^2 = c^2$
- List item with block math $$ \sum_{k=1}^{n} k = \frac{n(n+1)}{2} $$

Single-line block equation:

$$ \mathcal{L}(\theta) = -\sum_{i=1}^{N} y_i \log(\hat{y}_i) $$

Multi-line matrix equation:

$$
\nabla f(x) = \begin{bmatrix} \frac{\partial f}{\partial x_1} \\ \frac{\partial f}{\partial x_2} \end{bmatrix}
$$

## Custom Plugin Element

```rn-component:callout-card
title: Plugin Component Syntax
badge: Live Widget
body: Custom elements render inline while collapsed and reveal editable source on cursor entry.
```

## Embedded HTML/JS & SVG

![[attachments/demo-chart.html]]

![[attachments/diagram.svg]]
"#;

    if !vault_dir.join("Welcome.md").exists() {
        fs::write(vault_dir.join("Welcome.md"), welcome_md).map_err(|e| e.to_string())?;
    }
    if !vault_dir.join("Demo.md").exists() {
        fs::write(vault_dir.join("Demo.md"), demo_md).map_err(|e| e.to_string())?;
    }
    if !vault_dir.join("Architecture Notes.md").exists() {
        fs::write(vault_dir.join("Architecture Notes.md"), arch_md).map_err(|e| e.to_string())?;
    }
    if !attachments_dir.join("demo-chart.html").exists() {
        fs::write(attachments_dir.join("demo-chart.html"), demo_html)
            .map_err(|e| e.to_string())?;
    }
    if !attachments_dir.join("diagram.svg").exists() {
        fs::write(attachments_dir.join("diagram.svg"), demo_svg).map_err(|e| e.to_string())?;
    }

    ensure_default_fonts(&meta_dir.join("fonts"))?;

    Ok(())
}

const BUNDLED_FONT_FILES: &[(&str, &[u8])] = &[
    (
        "JetBrainsMono-Regular.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-Regular.ttf"),
    ),
    (
        "JetBrainsMono-Italic.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-Italic.ttf"),
    ),
    (
        "JetBrainsMono-Medium.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-Medium.ttf"),
    ),
    (
        "JetBrainsMono-SemiBold.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-SemiBold.ttf"),
    ),
    (
        "JetBrainsMono-Bold.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-Bold.ttf"),
    ),
    (
        "JetBrainsMono-BoldItalic.ttf",
        include_bytes!("../../../static/fonts/JetBrainsMono-BoldItalic.ttf"),
    ),
];

const BUNDLED_FONTS_CSS: &str = r#"@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Regular.ttf") format("truetype");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Italic.ttf") format("truetype");
  font-weight: 400;
  font-style: italic;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Medium.ttf") format("truetype");
  font-weight: 500;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-SemiBold.ttf") format("truetype");
  font-weight: 600;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-Bold.ttf") format("truetype");
  font-weight: 700;
  font-style: normal;
  font-display: swap;
}

@font-face {
  font-family: "JetBrains Mono";
  src: url("JetBrainsMono-BoldItalic.ttf") format("truetype");
  font-weight: 700;
  font-style: italic;
  font-display: swap;
}
"#;

pub(super) fn ensure_default_fonts(fonts_dir: &Path) -> Result<(), String> {
    if fonts_dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(fonts_dir).map_err(|e| e.to_string())?;
    for (name, bytes) in BUNDLED_FONT_FILES {
        fs::write(fonts_dir.join(name), bytes).map_err(|e| e.to_string())?;
    }
    fs::write(fonts_dir.join("jetbrains-mono.css"), BUNDLED_FONTS_CSS).map_err(|e| e.to_string())?;
    Ok(())
}

