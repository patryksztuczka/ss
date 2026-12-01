# Collage goldens

`collage-2.png`, `collage-3.png` and `collage-4.png` are exports of
`compose::collage`, made by its own renderer: the Electron app had no collages,
so there is nothing older to match. They guard against unintended changes to
collage output.

The cases are `golden_cases()` in `src/compose/collage.rs`: small synthetic
patterns plus `../compose/source.png` (it has an ICC profile, so the
colour-management path is covered too).

- `collage-2.png`: side by side, default style.
- `collage-3.png`: one large and two stacked (`1+2`), ratios 0.6 / 0.4, custom
  crop focus, inset 30, radius 60, Cool background.
- `collage-4.png`: 2 × 2, gap 40, ratios 0.45 / 0.55, shadow 70, no
  background, 16:9.

To regenerate them after a deliberate change to the output:

```sh
SS_BLESS_COLLAGE=1 cargo test collage_goldens
```

Then look at the new PNGs before committing them.
