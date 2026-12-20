# Delivery map

The original [companion](../spec/01-app-android.md) and [workstation](../spec/02-desktop.md) specifications define 114 and 150 requirements. The [private sync contract](../spec/05-cloud-sync.md) adds twelve shared requirements. IDs are scoped to the product.

## Evidence and outstanding work

| Area | Current implementation | Remaining acceptance work |
|---|---|---|
| Shared edits and Desktop A5 | Typed 0–9 labels, XMP, shared JPEG/RAW edits, rating undo and redo in nx-core and nx-library | Full desktop grid selection and batch editing |
| App C8, C10, E1, E7, H5 | Camera state, queue admission and retry policies, table-driven regression tests | Physical camera and network interruption testing |
| Desktop C6 and W3 | Preview and numeric gate boundaries | Calibrated camera corpus, full precision reporting and release gating |
| X1–X6 | Shared panel, HTTPS Git, S3, WebDAV, keyring, recovery key and QR image import | Verify OS keyring prompts, signed packages and live providers with disposable accounts |
| X7–X12 | Three-way merge, explicit trash, online-only media, folder policies, retries and in-app polling | Background scheduling after app exit, large-library benchmarks and provider-specific recovery tests |

The application home screens still use simulated camera and preview fixtures. The sync panel uses the selected filesystem library. Product acceptance requires end-to-end evidence beyond the presence of a model or fixture.

## Review groups

Read each row as a suggested vertical slice. Combine related rows when one implementation serves them. Each slice includes the data contract, both applicable user entry points, bounded branch tests and evidence from CI. The group numbers organize the backlog and carry no completion claim.

| Product | Priority | Group | Requirements |
|---|---|---|---|
| Shared | P0 | 1 | X1, X2, X5, X6 |
| Shared | P0 | 2 | X3, X4 |
| Shared | P0 | 3 | X7, X8, X9 |
| Shared | P0 | 4 | X10, X11, X12 |
| Desktop | P0 | 1 | D0, I1, I2, V1 |
| Desktop | P0 | 2 | D1, D2, D3, D4 |
| Desktop | P0 | 3 | K1, K2, K3, K4, K5 |
| Desktop | P0 | 4 | W1, W2, W3 |
| Desktop | P0 | 5 | E3, E4, E8 |
| Desktop | P0 | 6 | A1, A2, A3, A7, R1 |
| Desktop | P0 | 7 | A5, A9, A10 |
| Desktop | P0 | 8 | B1, B2 |
| Desktop | P0 | 9 | C1, C2, C6 |
| Desktop | P0 | 10 | Q1, Q3, Q5 |
| Desktop | P0 | 11 | K6, K7 |
| Desktop | P0 | 12 | I4, I5, T5 |
| Desktop | P0 | 13 | E1, E2 |
| Desktop | P0 | 14 | F1, F2 |
| Desktop | P0 | 15 | G1, G2 |
| Desktop | P0 | 16 | G5, G6, G7 |
| Desktop | P0 | 17 | J1, J2 |
| Desktop | P0 | 18 | C9, E9, R3 |
| Desktop | P0 | 19 | L1, L2 |
| Desktop | P0 | 20 | M1 |
| Desktop | P0 | 21 | T1, T2, T3, T4 |
| Desktop | P0 | 22 | C10, U1, U3, U4 |
| Desktop | P0 | 23 | U2, S4 |
| Desktop | P0 | 24 | S1, S2, V2, V3 |
| Desktop | P1 | 1 | A4, A6, A8 |
| Desktop | P1 | 2 | B3, B4, B5, B6, B8 |
| Desktop | P1 | 3 | C3, C4, C5, C8, R2 |
| Desktop | P1 | 4 | D5, D6 |
| Desktop | P1 | 5 | E5, E6, E7, E10 |
| Desktop | P1 | 6 | F3, F6 |
| Desktop | P1 | 7 | G3, G4, G8 |
| Desktop | P1 | 8 | H1, H2, H3, H4, U5 |
| Desktop | P1 | 9 | I3, Q2 |
| Desktop | P1 | 10 | J3, J4, J5, J7, R4 |
| Desktop | P1 | 11 | L3, L4, W4 |
| Desktop | P1 | 12 | M2, M3, N1 |
| Desktop | P1 | 13 | O1, O2, O6, V4 |
| Desktop | P1 | 14 | P1, P2, P5, P6, V5 |
| Desktop | P1 | 15 | S3, S5, T6 |
| Desktop | P2 | 1 | B7, B9 |
| Desktop | P2 | 2 | C7, J6 |
| Desktop | P2 | 3 | D7, W5 |
| Desktop | P2 | 4 | F4, F5, H5 |
| Desktop | P2 | 5 | H6, I6 |
| Desktop | P2 | 6 | L5, L6, Q4 |
| Desktop | P2 | 7 | M4, M5 |
| Desktop | P2 | 8 | N2, N3 |
| Desktop | P2 | 9 | O3, O4, O5 |
| Desktop | P2 | 10 | P3, P4, P7 |
| Desktop | P2 | 11 | R5 |
| App | P0 | 1 | K1, K2, K3 |
| App | P0 | 2 | N1, N2, P4, P5 |
| App | P0 | 3 | A1, A2, I6 |
| App | P0 | 4 | A3, A4, A7, A8, P2 |
| App | P0 | 5 | B1, B2, B3 |
| App | P0 | 6 | C1, Q3 |
| App | P0 | 7 | C2, C3, C4, C5, C6 |
| App | P0 | 8 | D1, D2, D3, F1, Q2 |
| App | P0 | 9 | D4, D5 |
| App | P0 | 10 | G1 |
| App | P0 | 11 | E1, E2, E3, J1, J2 |
| App | P0 | 12 | E4, E5, E7, H5, H6 |
| App | P0 | 13 | H1, H3, P1 |
| App | P0 | 14 | H2 |
| App | P0 | 15 | L1, L3, P6, Q6 |
| App | P0 | 16 | I2, M1, P3 |
| App | P0 | 17 | O1, O2, Q1 |
| App | P1 | 1 | A5, A6, B4 |
| App | P1 | 2 | B5, B6, B7, Q4 |
| App | P1 | 3 | C7, C8, C10 |
| App | P1 | 4 | D6, D7, D9, K4 |
| App | P1 | 5 | E6, E8, H7 |
| App | P1 | 6 | F2, F3, F4, F5, F7 |
| App | P1 | 7 | G2, G5 |
| App | P1 | 8 | H4, H8, H10 |
| App | P1 | 9 | I1, I3, I4, I5 |
| App | P1 | 10 | J3, M3 |
| App | P1 | 11 | L2, L4, N3, N4, N5 |
| App | P1 | 12 | O3, O4, O5, Q5 |
| App | P2 | 1 | C9, C11, C12 |
| App | P2 | 2 | D8, G4 |
| App | P2 | 3 | F6, G3, G6 |
| App | P2 | 4 | H9 |
| App | P2 | 5 | J4, L5 |
| App | P2 | 6 | K5, N6 |
| App | P2 | 7 | M2, M4 |
