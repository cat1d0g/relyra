# relyra. UI design system

The current first-run prototype imports `relyra-design-system.css` first and
`onboarding-preview.css` second. The Runtime web UI uses the same React components and tokens. Its working area fills the window; the decorative pattern and elevated central card are reserved for onboarding.

## Foundations

- System font, light/dark theme, lavender accent, neutral surfaces.
- Semantic color variables: `--bg`, `--panel`, `--soft`, `--ink`, `--sub`,
  `--line`, `--accent`, `--green`, `--btn`, `--on`.
- Shared radius, focus ring, motion and shadow variables; reduced-motion support.
- Titles, leading text and secondary explanatory text.

## Components

- `.primary`, `.secondary`, `.textbtn`: primary, secondary and low-emphasis
  actions. Enabled actions use foreground contrast; disabled actions use opacity.
- `.field`, `.fields`, `.file-row`: form fields and a native file-picker action.
- `.slider-row`, `.slider-head`, `.range-labels`: resource sliders.
- `.rows`, `.row`, `.status`, `.choice`, `.pack`: lists, statuses,
  choice cards and checkbox tiles.
- `.progress`, `.spinner`, `.info-circle`, `.dep-reveal`:
  feedback and animated disclosure.

Keep layout-specific rules in the screen stylesheet. Prefer existing component
classes and tokens instead of defining new colors and button styles for each
screen.

## React components

Use the exports from `relyra-design-system.jsx` for new screens: Button,
Title, Choice, SelectField, FileField, Slider, CheckCard, Progress, StatusRow,
Disclosure, InfoNote, PaseoBrand, ExternalLink and AnimatedCard.
The HTML prototype loads the local React bundle; rebuild it using
`npm run build:preview` after changing JSX. No CDN or network is needed for the
preview itself. Runtime bundles the same design-system source through its local build.

AnimatedCard is mounted across onboarding screens. It interpolates the shell
height only when content's natural height changes. Progress and disclosure
retain their own local transitions; content does not replay entrance animations. The approved onboarding backdrop uses the outlined brand pattern with 1.5px blur, a sparse bottom accent, and the soft `--onboarding-shadow` token. The archived reference is `reference/onboarding-approved/onboarding-approved-blur.html`.
