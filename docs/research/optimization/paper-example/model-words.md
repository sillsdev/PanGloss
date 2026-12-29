# The model on single words

Output of `python3 model.py WORD` for the words that the paper quotes, recorded on 2026-12-28 from the `model.py` in this folder. The first table is Table 2 of the paper. The lines after each table are set as a list here, and "none" stands where the program prints no reading. "alone" and "all but" give $T$ with one strategy in use and with one left out, in the order of the paper: 1 look ahead, 2 one stand-in, 3 once each, 4 settle at load, 5 cheap question first.

## nemakisakasi

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 4 | 170 | 158 | 3.81 | 5.94 | 5.43 | 20885 | 6 | 6 |
| + 2 one stand-in | 1 | 72 | 54 | 2.35 | 5.97 | 6.25 | 6305 | 6 | 6 |
| + 1 look ahead | 1 | 9 | 0 | 2.11 | 6.26 | 9.97 | 1186 | 6 | 6 |
| + 3 once each | 1 | 9 | 0 | 1.00 | 7.00 | 13.32 | 839 | 6 | 6 |
| + 4 settle at load | 1 | 9 | 0 | 1.00 | 2.33 | 21.05 | 442 | 6 | 6 |
| + 5 cheap question first | 1 | 9 | 0 | 1.00 | 2.33 | 20.14 | 423 | 6 | 6 |

- alone: 1 3555, 2 6305, 3 10321, 4 7172, 5 8582
- all but: 1 1771, 2 1353, 3 505, 4 453, 5 442
- readings: my+stone+net+PL+in; my+stone+net+PL+in; my+stone+net+PL+in; my+stone+net+PL+in; my+stone+net+PL+in; my+stone+net+PL+in

## nematsi

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 1 | 22 | 16 | 1.41 | 6.77 | 3.28 | 688 | 2 | 2 |
| + 2 one stand-in | 1 | 22 | 16 | 1.41 | 6.77 | 3.28 | 688 | 2 | 2 |
| + 1 look ahead | 1 | 5 | 1 | 1.20 | 7.67 | 4.74 | 218 | 2 | 2 |
| + 3 once each | 1 | 5 | 1 | 1.00 | 7.80 | 5.62 | 219 | 2 | 2 |
| + 4 settle at load | 1 | 5 | 1 | 1.00 | 1.80 | 10.78 | 97 | 2 | 2 |
| + 5 cheap question first | 1 | 5 | 1 | 1.00 | 1.80 | 11.67 | 105 | 2 | 2 |

- alone: 1 218, 2 688, 3 642, 4 192, 5 339
- all but: 1 272, 2 105, 3 88, 4 125, 5 97
- readings: my+stone+in; my+stone+in

## matpilu

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 1 | 10 | 8 | 1.00 | 6.70 | 4.39 | 294 | 1 | 1 |
| + 2 one stand-in | 1 | 10 | 8 | 1.00 | 6.70 | 4.39 | 294 | 1 | 1 |
| + 1 look ahead | 1 | 2 | 0 | 1.00 | 8.50 | 6.88 | 117 | 1 | 1 |
| + 3 once each | 1 | 2 | 0 | 1.00 | 8.50 | 7.53 | 128 | 1 | 1 |
| + 4 settle at load | 1 | 2 | 0 | 1.00 | 1.50 | 18.33 | 55 | 1 | 1 |
| + 5 cheap question first | 1 | 2 | 0 | 1.00 | 1.50 | 16.00 | 48 | 1 | 1 |

- alone: 1 117, 2 294, 3 338, 4 95, 5 112
- all but: 1 120, 2 48, 3 37, 4 58, 5 55
- readings: stone+fish

## makisaka

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 4 | 52 | 48 | 2.15 | 6.89 | 4.71 | 3636 | 2 | 2 |
| + 2 one stand-in | 1 | 21 | 15 | 1.38 | 6.93 | 5.58 | 1122 | 2 | 2 |
| + 1 look ahead | 1 | 4 | 0 | 1.25 | 7.80 | 8.64 | 337 | 2 | 2 |
| + 3 once each | 1 | 4 | 0 | 1.00 | 8.00 | 10.38 | 332 | 2 | 2 |
| + 4 settle at load | 1 | 4 | 0 | 1.00 | 2.00 | 20.25 | 162 | 2 | 2 |
| + 5 cheap question first | 1 | 4 | 0 | 1.00 | 2.00 | 18.25 | 146 | 2 | 2 |

- alone: 1 944, 2 1122, 3 2555, 4 1193, 5 1491
- all but: 1 440, 2 419, 3 122, 4 168, 5 162
- readings: stone+net+PL; stone+net+PL

## makisa

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 2 | 14 | 12 | 1.36 | 6.63 | 4.13 | 520 | 1 | 1 |
| + 2 one stand-in | 1 | 10 | 7 | 1.00 | 6.70 | 4.43 | 297 | 1 | 1 |
| + 1 look ahead | 1 | 2 | 0 | 1.00 | 8.50 | 6.88 | 117 | 1 | 1 |
| + 3 once each | 1 | 2 | 0 | 1.00 | 8.50 | 7.53 | 128 | 1 | 1 |
| + 4 settle at load | 1 | 2 | 0 | 1.00 | 2.50 | 13.20 | 66 | 1 | 1 |
| + 5 cheap question first | 1 | 2 | 0 | 1.00 | 2.50 | 10.40 | 52 | 1 | 1 |

- alone: 1 183, 2 297, 3 493, 4 224, 5 219
- all but: 1 139, 2 82, 3 41, 4 60, 5 66
- readings: stone+net

## maka

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 2 | 16 | 14 | 1.31 | 6.57 | 2.65 | 366 | 1 | 1 |
| + 2 one stand-in | 1 | 9 | 7 | 1.11 | 6.60 | 3.20 | 211 | 1 | 1 |
| + 1 look ahead | 1 | 3 | 1 | 1.00 | 8.33 | 4.00 | 100 | 1 | 1 |
| + 3 once each | 1 | 3 | 1 | 1.00 | 8.33 | 4.40 | 110 | 1 | 1 |
| + 4 settle at load | 1 | 3 | 1 | 1.00 | 2.33 | 8.14 | 57 | 1 | 1 |
| + 5 cheap question first | 1 | 3 | 1 | 1.00 | 2.33 | 8.00 | 56 | 1 | 1 |

- alone: 1 163, 2 211, 3 364, 4 153, 5 218
- all but: 1 113, 2 89, 3 46, 4 71, 5 57
- readings: stone+PL

## matka

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 2 | 18 | 16 | 1.50 | 6.74 | 3.13 | 570 | 1 | 0 |
| + 2 one stand-in | 1 | 11 | 9 | 1.18 | 6.77 | 3.72 | 327 | 1 | 0 |
| + 1 look ahead | 1 | 4 | 2 | 1.00 | 8.25 | 4.58 | 151 | 1 | 0 |
| + 3 once each | 1 | 4 | 2 | 1.00 | 8.25 | 5.03 | 166 | 1 | 0 |
| + 4 settle at load | 1 | 4 | 2 | 1.00 | 2.00 | 10.25 | 82 | 1 | 0 |
| + 5 cheap question first | 1 | 4 | 2 | 1.00 | 2.00 | 9.75 | 78 | 1 | 0 |

- alone: 1 251, 2 327, 3 522, 4 211, 5 302
- all but: 1 152, 2 128, 3 63, 4 100, 5 82
- readings: none

## panami

| Strategies in use | forms | D | dead | m | r | c | T | candidates | readings |
|---|---|---|---|---|---|---|---|---|---|
| none | 1 | 8 | 8 | 1.00 | 6.50 | 4.08 | 212 | 0 | 0 |
| + 2 one stand-in | 1 | 8 | 8 | 1.00 | 6.50 | 4.08 | 212 | 0 | 0 |
| + 1 look ahead | 1 | 1 | 1 | 1.00 | 9.00 | 7.78 | 70 | 0 | 0 |
| + 3 once each | 1 | 1 | 1 | 1.00 | 9.00 | 8.44 | 76 | 0 | 0 |
| + 4 settle at load | 1 | 1 | 1 | 1.00 | 2.00 | 18.00 | 36 | 0 | 0 |
| + 5 cheap question first | 1 | 1 | 1 | 1.00 | 2.00 | 16.00 | 32 | 0 | 0 |

- alone: 1 70, 2 212, 3 245, 4 68, 5 83
- all but: 1 89, 2 32, 3 26, 4 37, 5 36
- readings: none
