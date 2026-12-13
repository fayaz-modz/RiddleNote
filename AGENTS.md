# Agent Guidelines

- Read `../context.md` for full project context before starting work.
- Before using `ui-sdk`, follow the `ui-sdk` skill if it's installed, and read `node_modules/@ui-sdk/svelte/docs/llms.txt`.
- To build a new component, also search `node_modules/@ui-sdk/svelte/docs/core.md` by heading, and read `rendering.md` next to it.
- Preserve the stable DOM contract (`id`, `.rn-*` classes, `data-rn-*` attributes, and wrapper `div` nesting) so themes and plugins do not break across minor versions.
