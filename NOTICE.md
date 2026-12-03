# Third-party notices

Encordia is licensed under MIT OR Apache-2.0 (see `LICENSE-MIT` and
`LICENSE-APACHE`). It includes or derives from the following third-party work.

## Agent skills

Several skills in `.agents/skills/` (among them `grill-me`, `grilling`,
`grill-with-docs`, `to-spec`, `to-tickets`, `implement`, `triage`, `tdd`,
`codebase-design` and `domain-modeling`) come from
[mattpocock/skills](https://github.com/mattpocock/skills) (MIT License,
Copyright (c) Matt Pocock) and were customized for this project. See
`docs/workflow.md` for which ones.

## Fonts

The web interface and the design mockup (`docs/design/mockup/fonts/`) embed,
through `@fontsource`, these fonts under the
[SIL Open Font License 1.1](https://openfontlicense.org):

- DM Sans, Copyright 2014 The DM Sans Project Authors
  (https://github.com/googlefonts/dm-fonts)
- Space Grotesk, Copyright 2020 The Space Grotesk Project Authors
  (https://github.com/floriankarsten/space-grotesk)

## Model prices

Cost estimates use the public [LiteLLM](https://github.com/BerriAI/litellm)
price table (MIT License), downloaded at runtime. It is not redistributed with
Encordia.

## Dependencies

Rust and npm dependencies keep their own licenses, listed in `Cargo.lock` and
`web/package-lock.json`.
