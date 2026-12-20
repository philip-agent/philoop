# Open Audio Control (OAC) v1 Specification

**Status:** Draft v1 (implemented in `oac-spec` and `oac-ui`)  
**Scope:** Format-agnostic, zero-Wasm, zero-GUI AI-native modular control plane for audio plugins across **VST3**, **CLAP**, **AU**, and **PACT**.

---

## 1. Motivation & Positioning

Traditional audio plugin formats (VST3, AU, CLAP) couple DSP execution with monolithic vendor-owned GUIs and expose flat numeric parameter tables that lack rich curves, semantic tools, or modular layout decomposition. When an AI collaborator wants to help a musician dial in a sound, it is forced to either overwhelm the user with hundreds of raw sliders or resort to brittle foreground screen-clicking.

**OAC (Open Audio Control)** is an optional, format-agnostic control standard that sits **across** VST3, CLAP, AU, and PACT:

- **Commercial native plugins** (e.g., Serum, Kontakt, FabFilter) keep their native binaries, copy protection, sample libraries, and monolithic GUIs completely untouched. A host can automatically bridge their parameters into an OAC `Manifest` (or a vendor can ship an optional `.oac.json` sidecar/extension to expose richer parameter curves, structured state, telemetry, modular Views, and semantic tools).
- **PACT cores** implement OAC natively.
- **Zero styling lock-in:** Visual styling (`ThemeSpec`) belongs strictly to the host (or user-selected theme pack). Plugins never ship hardcoded CSS, pixel bitmaps, or custom draw callbacks inside OAC.
- **Host Stock UI fallback:** If a plugin ships zero modular Views (or the musician chooses Stock UI), the host renders its own separate Stock UI (e.g., Philoop's FL-styled grouped knobs).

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

#### Three Ways a View Appears
1. **Plugin-bundled Views:** A plugin may ship 0, 1, or several named Views (e.g., `"macro"`, `"full"`).
2. **Agent Just-In-Time Micro-Surfaces:** An AI collaborator can validate and pin a temporary 2-to-4-control `ViewSpec` tailored to the exact musical task (e.g., `"Bass Punch"`), hiding 200 irrelevant parameters while giving the musician direct hands-on control.
3. **Host Stock UI Fallback:** Whenever `active_view` is absent (plugin shipped no Views or user selected Stock UI), the host renders its own separate Stock UI.

---

### Layer 3 — Host-Owned Themes & Control Skins (`ThemeSpec`)

Styling belongs exclusively to the DAW or user theme pack:

- `palette`: `#RRGGBB` / `#RRGGBBAA` tokens (`background`, `panel`, `border`, `accent`, `accent_secondary`, `text`, `muted`, `warn`, `meter_low`, `meter_mid`, `meter_high`).
- `spacing`, `font_scale`.
- `default_control` and named `control_skins` map (`cap`: `"flat"` | `"beveled"` | `"ring_only"` | `"hardware"`, `sweep_degrees`, `arc_width`, `tick_marks`, `corner_radius`, optional `accent_override`).

Reference crates:
- `oac/spec` (`oac-spec`): zero-GUI Rust data model, curve math, formatting, and validation.
- `oac/ui` (`oac-ui`): standalone `egui` renderer implementing Layers 2 & 3 with zero DAW-specific dependencies.
