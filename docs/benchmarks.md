# Benchmarks

`cargo run --release -p taglio-app --example benchmark` on a drawing with 10,000 shapes and 100,000 segments.
Targets are for keeping the interface fluid. One run on one computer; expect some variation.

**Computer:** Intel Core i9-12900H (20 threads), 32 GB RAM, Windows 11 Pro, release build, 28 December 2026.
Drawing on the graphics card is not part of the figures.

| Step | ms | Target |
| --- | ---: | --- |
| First display (outlines and bounds) | 28.5 | within 1000 |
| Move one shape (edit and undo step) | 1.4 | within 16 |
| Update the display after it | 2.8 | within 16 |
| 1000 hit tests | 649.7 | within 1000 |
| Rubber-band selection of a quarter | 4.5 | within 100 |
| Move everything | 3.8 | within 100 |
| Update the display after it | 21.7 | within 1000 |
| Undo | 0.0 | within 16 |
| Save | 309.0 |
| (file size, MB) | 1.2 |
| Load | 198.6 |
| Plan the job (runs in the background) | 372.8 |
| Encode G-code | 1251.2 |

310000 moves, 6.4 MB of G-code
