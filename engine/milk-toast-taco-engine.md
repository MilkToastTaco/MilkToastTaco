# THE MILK TOAST TACO ENGINE! (V0.1 design doc)

- Rust based engine for Milk Toast Taco
- **PyO3** - Rust uses PyO3 to expose functions to Python as if they were native Python modules!
- Windowing managed by python (Python passes rust window handle) Then python can manage input etc, and just feed information to Rust (Which will handle proformance critical stuff like *rendering* and *physics*)
- Rapier Physics (eventually, not at first)


### Misc Ideas:
- `F11` in-game to open **World Editor**!