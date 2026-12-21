# Open Audio Control (OAC) v1 Specification

**Status:** Draft v1 (implemented in `oac-spec` and `oac-ui`)  
**Scope:** Format-agnostic, zero-Wasm, zero-GUI AI-native modular control plane for audio plugins across **VST3**, **CLAP**, **AU**, and **PACT**.

---

## 1. Motivation & Positioning

Traditional audio plugin formats (VST3, AU, CLAP) couple DSP execution with monolithic vendor-owned GUIs and expose flat numeric parameter tables that lack rich curves, semantic tools, or modular layout decomposition. When an AI collaborator wants to help a musician dial in a sound, it is forced to either overwhelm the user with hundreds of raw sliders or resort to brittle foreground screen-clicking.

**OAC (Open Audio Control)** is an optional, format-agnostic **AI-agent control plane and dynamic UI standard** that sits **across** VST3, CLAP, AU, and PACT:

- **Plugins own their own deterministic UI:** Commercial native plugins (Serum, Kontakt, FabFilter) keep their native VST3/CLAP binaries, DRM, sample libraries, and monolithic GUIs untouched, and PACT plugins may ship their own portable monolithic `FaceplateSpec` inside `.pact`.
- **OAC belongs to AI agents:** Agents use OAC Layer 1 to inspect parameters, telemetry, state, and semantic tools headlessly across every format — and OAC Layer 2 (`ViewSpec`) to synthesize focused, temporary task surfaces on demand (hiding 100 irrelevant knobs or combining controls across multiple plugins/tracks) without fighting monolithic plugin UIs or clicking pixels.
- **Zero styling lock-in:** OAC dynamic surfaces always adopt the host's `ThemeSpec` (Layer 3), while headless plugins without a monolithic UI fall back to the host's separate Stock UI.

---

## 2. Three-Layer Architecture

### Layer 1 — Semantic Introspection (`Manifest`, `ParamSpec`, `TelemetrySpec`, `ToolSpec`)

Every OAC-compatible plugin (native PACT or bridged VST3/CLAP/AU) is described by a JSON `Manifest`:

```json
{
  "id": "org.example.acid-sub",
  "name": "Acid Sub",
  "vendor": "Example Audio",
  "version": "1.0.0",
  "category": "instrument",
  "description": "Polyphonic acid bass synthesizer",
  "audio_inputs": [],
  "audio_outputs": [{ "name": "Main", "channels": 2, "main": true }],
  "latency_samples": 0,
  "tail_samples": 4800,
  "voices": 8,
  "capabilities": {
    "note_input": true,
    "poly_expression": true,
    "structured_state": true,
    "custom_tools": true,
    "transport": true,
    "sidechain": false
  },
  "params": [
    {
      "id": 0,
      "key": "filter/cutoff",
      "name": "Cutoff",
      "group": "Filter",
      "unit": "Hz",
      "kind": "float",
      "min": 40.0,
      "max": 18000.0,
      "default": 1200.0,
      "curve": "log",
      "automatable": true,
      "modulatable": true,
      "readonly": false
    }
  ],
  "telemetry": [
    { "id": 0, "key": "peak", "name": "Peak", "kind": "meter", "len": 2 }
  ],
  "tools": [
    {
      "name": "brighten",
      "description": "Open filter cutoff and add saturation",
      "input_schema": {
        "type": "object",
        "properties": {
          "multiplier": { "type": "number" },
          "drive_db": { "type": "number" }
        }
      }
    }
  ]
}
```

#### Parameter Kinds & Curves
- `kind`: `"float"` | `"int"` | `"bool"` | `"enum"` (with `labels: string[]`).
- `curve`: `"linear"` | `"log"` (`min > 0`) | `"exp"` (`min > 0`) | `"skew"` (power exponent via `skew: f64`).
- Plain values live in `[min, max]`; UI widgets travel in normalized `[0, 1]` via `ParamSpec::normalize` and `ParamSpec::denormalize`.

#### Telemetry Kinds
- `"meter"` (peak/RMS per channel), `"curve"` (transfer/EQ points), `"scope"` (waveform buffer), `"spectrum"` (frequency bins), `"voices"` (active polyphony count), `"scalar"`.
- Maximum `len` per telemetry stream: `4096` floats (`MAX_TELEMETRY_FLOATS`).

#### Semantic Tools (`ToolSpec`)
Plugins may expose high-level musical actions (`"randomize_patch"`, `"brighten"`, `"match_lufs"`, `"add_eq_band"`) callable directly by AI agents (via MCP) or by UI `button` controls, accepting a JSON object conforming to `input_schema`.

---

### Layer 2 — Modular Composable Views (`ViewSpec` & `ViewNode`)

A `ViewSpec` is a pure declarative tree referencing **only** parameter keys, telemetry keys, and tool names from Layer 1:

```json
{
  "id": "bass-punch",
  "title": "Bass Punch",
  "preferred_width": 320,
  "root": {
    "node": "layout",
    "kind": "row",
    "children": [
      {
        "node": "layout",
        "kind": "group",
        "title": "Tone",
        "children": [
          { "node": "control", "kind": "knob", "param": "filter/cutoff", "emphasis": "accent" },
          { "node": "control", "kind": "button", "tool": "brighten", "label": "Brighten" }
        ]
      },
      { "node": "visualizer", "kind": "meter", "telemetry": "peak", "height": 48 }
    ]
  }
}
```

#### Node Variants (`node`)
1. `"layout"` — `kind`: `"row"` | `"column"` | `"grid"` (optional `columns`) | `"group"` (optional `title`) | `"tabs"` | `"split"`, `children: ViewNode[]`.
2. `"control"` — `kind`: `"knob"` | `"fader"` | `"toggle"` | `"select"` | `"xy_pad"` | `"envelope"` | `"eq_curve"` | `"button"`, bound via `param` / `params` / `tool` + optional `tool_args`, `label`, `size` (`"sm"` | `"md"` | `"lg"`), `emphasis` (`"normal"` | `"accent"` | `"muted"` | `"warn"`), and optional theme slot `skin`.
3. `"visualizer"` — `kind`: `"meter"` | `"scope"` | `"spectrum"` | `"response_curve"` | `"voice_leds"`, bound via `telemetry`, optional `label` and `height`.
4. `"label"` — `text`, `emphasis`.
5. `"spacer"` — `size`.

#### Role of OAC Views vs Plugin UI
1. **Plugin's own deterministic UI (outside OAC):** Monolithic VST3/CLAP/AU native windows or PACT's portable `FaceplateSpec`. Loaded automatically whenever the musician opens a plugin normally.
2. **Agent Just-In-Time Micro-Surfaces (OAC Layer 2):** An AI collaborator validates and pins a temporary 2-to-4-control `ViewSpec` tailored to the exact musical task (e.g., `"Bass Punch"`), hiding irrelevant parameters while giving the musician direct hands-on control. Dismissing it returns straight to the plugin's own UI.
3. **Host Stock UI Fallback (outside OAC):** Whenever a plugin is headless (ships no monolithic UI of its own), the host renders its own separate Stock UI.

---

### Layer 3 — Modular Themes & Control Skins (`ThemeSpec`)

Styling is modular and decoupled from both DSP and View layout. **PACT v1 plugins MUST ship a validated `ThemeSpec`** (and OAC-enabled VST3/CLAP/AU plugins may optionally export one) so any OAC host renders agent-synthesized dynamic Views in the plugin's own visual identity, falling back to the DAW's host theme when none is supplied:

- `palette`: `#RRGGBB` / `#RRGGBBAA` tokens (`background`, optional `background_top` gradient stop, `panel`, `screen`, `border`, `accent`, `accent_secondary`, `text`, `muted`, `warn`, `meter_low`, `meter_mid`, `meter_high`, and `glow: bool`).
- `spacing`, `font_scale`.
- `default_control` and named `control_skins` map (including automatic `"param:<key>"` per-parameter overrides, with `cap`: `"flat"` | `"beveled"` | `"ring_only"` | `"hardware"`, `sweep_degrees`, `arc_width`, `tick_marks`, `corner_radius`, optional `accent_override`).

Reference crates:
- `oac/spec` (`oac-spec`): zero-GUI Rust data model, curve math, formatting, and validation.
- `oac/ui` (`oac-ui`): standalone `egui` renderer implementing Layers 2 & 3 with zero DAW-specific dependencies.
