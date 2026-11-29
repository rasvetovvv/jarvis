---
name: Jarvis
description: A Ukrainian Windows assistant in the supplied Zenith launcher's dark visual identity.
colors:
  background: "#08090b"
  workspace: "#0c0d10e6"
  ink: "#f4f4f5"
  muted: "#a0a1a8"
  quiet: "#7d7e87"
  divider: "rgba(255,255,255,.085)"
  primary: "#eeeeef"
  primary-ink: "#1b1b20"
  primary-hover: "#fff"
  control-surface: "#ffffff05"
  control-hover: "#ffffff0c"
  control-border: "#ffffff19"
  control-ink: "#c8c9d2"
  field-surface: "#ffffff04"
  field-border: "#ffffff17"
  focus-ring: "#c3c4cd"
  ready: "#a9d9b4"
  offline: "#e8c689"
  stop: "#dc9ca2"
  dialog: "#17181d"
  toast: "#23242a"
typography:
  display:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "clamp(30px, 3.7vw, 46px)"
    fontWeight: 500
    lineHeight: 1.12
    letterSpacing: "-1.4px"
  headline:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "25px"
    fontWeight: 500
    letterSpacing: "-0.6px"
  title:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "19px"
    fontWeight: 500
    letterSpacing: "-0.4px"
  body:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.8
  control:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "12px"
    fontWeight: 500
    lineHeight: 1.2
  label:
    fontFamily: "SF Pro, Segoe UI, sans-serif"
    fontSize: "11px"
    fontWeight: 400
rounded:
  badge: "4px"
  chip: "7px"
  field: "8px"
  primary: "9px"
  navigation: "10px"
  composer: "12px"
  panel: "18px"
  window: "20px"
spacing:
  tight: "4px"
  compact: "8px"
  control: "10px"
  small: "12px"
  field: "14px"
  medium: "16px"
  section: "20px"
  inset: "24px"
  dialog: "28px"
  view: "32px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.primary-ink}"
    typography: "{typography.control}"
    rounded: "{rounded.primary}"
    padding: "11px 17px"
  button-primary-hover:
    backgroundColor: "{colors.primary-hover}"
  button-secondary:
    backgroundColor: "{colors.control-surface}"
    textColor: "{colors.control-ink}"
    typography: "{typography.label}"
    rounded: "{rounded.field}"
    padding: "9px 13px"
  button-secondary-hover:
    backgroundColor: "{colors.control-hover}"
    textColor: "{colors.primary-hover}"
  navigation:
    rounded: "{rounded.navigation}"
    height: "44px"
    padding: "0 13px"
  navigation-active:
    backgroundColor: "{colors.control-hover}"
  composer:
    backgroundColor: "{colors.field-surface}"
    rounded: "{rounded.composer}"
    padding: "14px 14px 9px"
  field:
    backgroundColor: "{colors.field-surface}"
    rounded: "{rounded.field}"
    height: "38px"
    padding: "0 12px"
  dialog:
    backgroundColor: "{colors.dialog}"
    rounded: "{rounded.panel}"
    padding: "{spacing.dialog}"
---

# Design System: Jarvis

## Overview

**Creative North Star: "The Personal Launcher"**

Jarvis is a native Windows assistant with a Rust backend and Tauri WebView2 interface. Its visual authority is the user's supplied Zenith launcher: black surfaces, a subdued dark ribbon image, SF Pro type, white controls and fine translucent edges. This contract records the implemented redesign; the earlier light Tk interface is obsolete.

The interface is quiet and compact. White controls identify direct actions, graphite panels organise work, and the ribbon remains an atmospheric backdrop beneath readable surfaces. Ukrainian copy names real connection, microphone and activity states. The waveform responds to enabled listening or speaking; it is a state indicator rather than an audio-level meter.

**Key Characteristics:**

- Black shell with a faint supplied ribbon background.
- SF Pro typography, restrained white controls and fine translucent dividers.
- A persistent desktop navigation rail and bottom Stop control.
- Written state labels alongside semantic connection colours.
- Motion driven by actual application state and disabled by reduced-motion preferences.

The palette and component tokens above are normative. Their implementation is `ui/style.css`; behaviour is in `ui/app.js` and semantic markup in `ui/index.html`. Asset provenance is recorded in `ui/assets/PROVENANCE.md`.

## Colors

The palette is predominantly black and neutral white; colour appears in compact operational signals.

### Primary

- **Control White** (`primary`, `primary-hover`): filled microphone, save and approval actions, with dark text. Brightening on hover is the main action response.

### Secondary

- **Ready Green** (`ready`): connected services. Listening also has a pale green text treatment, always accompanied by its written state.
- **Offline Amber** (`offline`): disconnected services, busy activity and fired reminder emphasis. An offline service is explained with text and a route to settings.
- **Stop Rose** (`stop`): the small square in the persistent Stop control. Error toasts use a related rose border and text treatment.

### Neutral

- **Shell Black** (`background`): the window beneath the ribbon image.
- **Workspace Graphite** (`workspace`): the translucent main content surface.
- **Bright Ink** (`ink`), **Muted Ink** (`muted`) and **Quiet Ink** (`quiet`): content, supporting explanation and low-priority titlebar text respectively.
- **Translucent Edges** (`divider`, `control-border`, `field-border`): subtle separation of large surfaces, controls and inputs.
- **Control Mist** (`control-surface`, `control-hover`, `field-surface`): small tonal steps within the dark system.
- **Dialog Graphite** (`dialog`) and **Toast Graphite** (`toast`): opaque foreground feedback surfaces.

**The Written State Rule.** A status colour must have accompanying text; a dot alone never explains the microphone, account or voice connection state.

## Typography

**Display Font:** SF Pro, with Segoe UI and sans-serif fallbacks.

**Body Font:** The same family. Regular and Medium files are supplied locally; do not introduce a second type family to distinguish roles.

The type is compact and direct. Medium weight establishes hierarchy while subdued regular text carries explanations, timestamps and connection details. Supporting status labels are consistently (11px) in the final CSS overrides.

### Hierarchy

- **Display:** the two-line welcome heading uses `display`; height-specific overrides set it to (38px) at the primary viewport and (34px) in short windows. Its tight tracking belongs to this short heading.
- **Headline:** `headline` heads Memory, Reminders and Settings.
- **Title:** `title` heads the conversation; dialogs use (21px), medium weight and slightly tight tracking.
- **Body:** `body` carries selectable conversation responses, preserving line breaks and wrapping long text. Supporting copy and fields use (12px); record copy uses a (1.7) line-height.
- **Control:** `control` identifies primary actions; secondary controls and system labels use `label`. Navigation uses (13px).

**The Quiet Hierarchy Rule.** Establish emphasis through size, weight and placement before introducing a new colour or a new font.

## Layout

This system targets a native desktop window, with a primary viewport of (1220×790) and minimum of (920×650). It has no mobile webpage contract. The shell fills the available window, clips to its rounded outline and prevents body scrolling. Content lists and settings scroll inside the main panel.

At the primary viewport, a (76px) titlebar sits over a (202px) navigation rail and the main panel. The main panel has a (21px) right margin and (16px) bottom margin. Conversation content flexes into the available width beside a (224px) context column. The context column belongs to the conversation view; it is not repeated in Memory, Reminders or Settings. A (43px) statusbar spans the window below every view, keeping Stop available.

At widths up to (1100px), the rail becomes (175px), the context column (190px), and view padding reduces. At heights up to (740px), the titlebar becomes (62px), welcome spacing tightens, and the welcome waveform, suggestion chips and context footer are hidden. The command composer and microphone action remain visible. Between heights of (741px) and (850px), the welcome uses a smaller emblem and tighter spacing. The two reviewed viewports are captured in `.impeccable/review/1220x790.png` and `.impeccable/review/920x650.png`; they show the browser design-preview banner, which is absent in native use.

Settings uses two input columns. Navigation remains a rail at the minimum window size. Memory and reminders use full-width record rows with separators, wrapping text and compact trailing actions; avoid turning each saved item into an elevated card.

## Elevation & Depth

The main interface uses tonal layering and hairline borders. The ribbon image is centred, covers the shell and sits at (0.22) opacity; the main panel's translucent graphite keeps it subordinate to content. Resting navigation, records and service blocks have no raised card shadows.

### Shadow Vocabulary

- **Toast:** `0 8px 24px #0008`, a compact notification above the bottom bar.
- **Dialog:** `0 20px 90px #0009`, paired with a `#000a` backdrop and (6px) blur to isolate a decision.

**The Foreground Decision Rule.** Reserve cast shadows and backdrop blur for dialogs and transient feedback; organise ordinary work through tone and dividers.

## Shapes

The window has the softest large outline (`window`), the main panel and dialogs use `panel`, and inputs and buttons step down to smaller radii. These are desktop controls rather than pill-shaped calls to action. The composer has its own intermediate `composer` radius.

Original inline SVG icons use open geometric strokes, rounded ends and joins. Standard icons are (20px) with a (1.55) stroke; compact controls use smaller icons. The white J tile is the Jarvis brand marker. The welcome waveform has no enclosing card, fill or border in the final implementation.

## Components

### Buttons

Primary buttons are white, medium-weight controls with dark ink, a subtle border, a minimum height of (40px) and the `button-primary` padding. The welcome microphone action is at least (228px) wide and (44px) high. Secondary buttons are translucent, lightly outlined and at least (36px) high. Text and icon actions stay flat until hover.

Buttons brighten on hover and move down (1px) while pressed. Background and colour transitions take (180ms); press movement takes (150ms). Keyboard focus uses a visible `focus-ring` outline (2px), offset (4px). Disabled buttons have (0.38) opacity and a wait cursor. Sending is disabled while a command is busy; Stop stays available.

### Navigation and tabs

The rail uses icon-and-label buttons with a subtle filled active state and (44px) height. Counts report stored records. Memory has separate Facts and Notes buttons, with an underline on the active subview. Hidden views use the native `hidden` attribute. The “1” badge beside Dialogue is currently visual; the implementation does not bind a number-key shortcut or expose `aria-current` on the active view.

Navigation is keyboard reachable through ordinary button focus. The brand returns to Dialogue, and entering Dialogue focuses the composer. Window buttons are labelled Minimise, Maximise and Hide to tray; the separate Quit action exits the application.

### Composer and inputs

The command composer has a translucent field surface, a fine border and `composer` padding. Focus within strengthens its border. The textarea has an accessible name, a (20000)-character limit, preserved newlines and no resize handle; send and microphone controls sit beneath it inside the field.

Enter sends a non-empty command; Shift+Enter inserts a newline. IME composition is respected. The microphone button uses `aria-pressed` and a written enabled/disabled label derived from application state. Settings fields have associated visible labels; URL, required and microphone-threshold constraints use native input validation. Fields use a (1px) focus outline offset (2px). There is no separate custom inline field-error component.

### Suggestion chips and model badge

Welcome suggestions are small outlined buttons with leading SVGs. Choosing one inserts editable text into the composer and moves focus there; it does not execute the example. They are hidden in short windows. The model badge is informational, showing the model and reasoning effort; it is not a selector or a connection indicator.

### Connection panel and empty states

Each service row pairs an icon, name, written status and small colour dot. Ready is green; missing authentication or voice service is amber. Voice setup guidance links to Settings. When ChatGPT is connected but VoiceStudio is unavailable, the copy explicitly keeps text chat available. The upcoming region shows up to three reminders or useful empty-state text.

The empty conversation offers one microphone action and editable examples. Empty Facts, Notes and Reminders show a short next step instead of fabricated records. Actual records preserve user text and timestamps. Record deletion requires a confirmation; reminder completion uses its named check action.

### Voice waveform, thinking and feedback

The welcome waveform is static when listening and speaking are off. A real listening state starts a (2.4s) vertical pulse; speaking uses (650ms). This animation represents state, not measured amplitude. New messages fade and move (4px) over (250ms); the thinking ellipsis pulses at (1.7s). All animation and transitions are removed under `prefers-reduced-motion: reduce`.

Conversation history is a labelled polite live log. Activity and toast containers have `role="status"`; message text remains selectable. Errors use written messages, a rose toast treatment and relevant activity text. Normal toasts last (5s), errors (10s). Voice failures distinguish missing models, license acceptance, connection loss and service errors. A reachable API with a missing model stays connected. After a final answer, activity shows voice preparation and playback separately; the text composer remains usable. The voice settings include a numeric speech tempo control, default 0.84, range 0.5–1.5. The decorative waveform and SVG symbol library are hidden from assistive technology. The current markup does not provide a separately labelled dialog heading relationship or semantic tablist; document these as limitations rather than assuming full accessibility validation.

### Stop and confirmation dialogs

The bottom Stop control is permanent and pairs text with a small rose square and the displayed Ctrl+Alt+F12 shortcut. Escape calls Stop when no dialog is open. In the confirmation dialog, Escape rejects the proposed action. The Rust backend owns the global shortcut registration; the web UI owns the visible button and Escape handling.

Confirmation uses the native modal dialog with the exact proposed action in wrapping, scrollable text, followed by Reject and Allow. The reminder dialog offers Keep in list and Done. Dialogs are at most (480px) wide with a (90vw) cap, `panel` corners and `dialog` padding. Preserve the action description and explicit decision labels.

## Do's and Don'ts

### Do:

- **Do** keep the supplied black, ribbon, SF Pro and white-control identity when adding screens.
- **Do** pair service and microphone state with readable Ukrainian labels.
- **Do** retain the permanent Stop control and internal scrolling at the minimum desktop window size.
- **Do** use the established focus outlines, native form controls and reduced-motion override.
- **Do** keep saved text selectable, wrap long content and offer an actionable empty state.
- **Do** record any added raster or font asset in the asset provenance file.

### Don't:

- **Don't** animate the waveform while listening and speaking are both off.
- **Don't** use colour alone to communicate readiness, failure or access state.
- **Don't** add decorative shadows to ordinary records or replace the desktop rail with a mobile navigation pattern.
- **Don't** execute suggestion chips immediately or describe an unimplemented badge as a keyboard shortcut.
- **Don't** claim browser-preview screenshots prove native backend, global hotkey or assistive-technology behaviour.
