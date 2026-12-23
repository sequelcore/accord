# Results of the pairs left incomplete

What `matched.py` prints from the compressed files, with the rows of the timings
in order. [README.md](README.md) says what it supports.

## Growth

| Allocator | Workload | Layout | Call | Repeats | Half to all | All to twice | Page faults at half, all and twice | Verdict |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- |
| system | apart 2048 | split | inline | 10,000 | 1.997 (1.972–2.021) | 2.003 (1.979–2.053) | 5,332, 4,604, 4,464 | passes |
| system | apart 2048 | split | indirect | 10,000 | 1.996 (1.993–2.004) | 2.007 (1.996–2.010) | 4,294, 4,481, 4,914 | passes |
| system | apart 2048 | split | callback | 10,000 | 1.995 (1.991–2.010) | 2.004 (1.993–2.013) | 4,174, 4,397, 4,548 | passes |
| system | apart 2048 | tree | inline | 4,000 | 2.049 (1.990–2.137) | 1.942 (1.847–2.047) | 1,276, 1,276, 1,276 | undecided |
| system | apart 2048 | tree | indirect | 4,000 | 2.022 (1.945–2.086) | 1.965 (1.927–2.022) | 1,275, 1,274, 1,275 | passes |
| system | apart 2048 | tree | callback | 4,000 | 2.011 (1.915–2.084) | 2.008 (1.918–2.091) | 1,274, 1,276, 1,276 | passes |
| system | duos 256 | split | inline | 120 | 2.185 (2.038–2.262) | 2.064 (1.996–2.157) | 2,992, 7,428, 15,888 | undecided |
| system | duos 256 | split | indirect | 120 | 2.169 (2.080–2.260) | 2.043 (1.987–2.101) | 2,920, 7,556, 15,057 | undecided |
| system | duos 256 | split | callback | 120 | 2.149 (2.109–2.232) | 2.102 (2.029–2.176) | 2,735, 7,423, 15,462 | fails |
| system | duos 256 | tree | inline | 300 | 1.996 (1.978–2.041) | 1.992 (1.974–2.008) | 1,201, 1,201, 1,200 | passes |
| system | duos 256 | tree | indirect | 300 | 1.998 (1.983–2.006) | 1.999 (1.987–2.010) | 1,199, 1,200, 1,198 | passes |
| system | duos 256 | tree | callback | 300 | 1.992 (1.981–2.011) | 1.995 (1.981–2.010) | 1,198, 1,200, 1,200 | passes |
| system | replace 2048 | split | inline | 200,000 | 1.948 (1.603–2.036) | 2.045 (1.929–2.260) | 4,572, 3,239, 3,164 | undecided |
| system | replace 2048 | split | indirect | 200,000 | 1.810 (1.536–2.182) | 2.089 (1.853–2.186) | 4,128, 3,244, 3,163 | undecided |
| system | replace 2048 | split | callback | 200,000 | 1.871 (1.438–2.045) | 1.957 (1.880–2.011) | 3,726, 3,270, 3,157 | undecided |
| system | replace 2048 | tree | inline | 100,000 | 2.006 (1.980–2.023) | 1.995 (1.980–2.026) | 1,274, 1,275, 1,275 | passes |
| system | replace 2048 | tree | indirect | 100,000 | 2.009 (1.987–2.035) | 2.000 (1.978–2.014) | 1,274, 1,274, 1,275 | passes |
| system | replace 2048 | tree | callback | 100,000 | 2.001 (1.988–2.018) | 2.006 (1.989–2.029) | 1,274, 1,276, 1,275 | passes |
| system | shared 2048 | split | inline | 40,000 | 2.002 (1.983–2.010) | 1.999 (1.994–2.003) | 2,980, 3,134, 2,649 | passes |
| system | shared 2048 | split | indirect | 40,000 | 2.003 (1.994–2.014) | 1.993 (1.987–2.010) | 2,660, 3,052, 2,903 | passes |
| system | shared 2048 | split | callback | 40,000 | 1.996 (1.983–2.012) | 1.998 (1.989–2.014) | 2,628, 3,216, 2,626 | passes |
| system | shared 2048 | tree | inline | 400,000 | 2.020 (1.994–2.063) | 1.990 (1.968–2.005) | 1,239, 1,238, 1,238 | passes |
| system | shared 2048 | tree | indirect | 400,000 | 2.001 (1.981–2.038) | 2.004 (1.978–2.020) | 1,236, 1,236, 1,238 | passes |
| system | shared 2048 | tree | callback | 400,000 | 2.008 (1.992–2.029) | 2.001 (1.985–2.018) | 1,234, 1,237, 1,238 | passes |
| mimalloc | apart 2048 | split | inline | 10,000 | 2.014 (1.975–2.045) | 2.004 (1.989–2.018) | 1,744, 1,745, 1,744 | passes |
| mimalloc | apart 2048 | split | indirect | 10,000 | 1.998 (1.988–2.008) | 2.002 (1.989–2.013) | 1,744, 1,744, 1,744 | passes |
| mimalloc | apart 2048 | split | callback | 10,000 | 1.987 (1.983–2.001) | 2.002 (1.987–2.011) | 1,746, 1,744, 1,746 | passes |
| mimalloc | apart 2048 | tree | inline | 4,000 | 1.987 (1.972–2.029) | 2.017 (1.981–2.031) | 1,602, 1,602, 1,601 | passes |
| mimalloc | apart 2048 | tree | indirect | 4,000 | 2.004 (1.986–2.024) | 1.994 (1.981–2.010) | 1,602, 1,603, 1,602 | passes |
| mimalloc | apart 2048 | tree | callback | 4,000 | 1.993 (1.985–2.025) | 2.008 (1.991–2.019) | 1,600, 1,600, 1,601 | passes |
| mimalloc | duos 256 | split | inline | 200 | 2.002 (1.975–2.018) | 1.999 (1.980–2.018) | 1,592, 1,594, 1,594 | passes |
| mimalloc | duos 256 | split | indirect | 200 | 1.991 (1.979–2.003) | 1.995 (1.976–2.014) | 1,592, 1,592, 1,594 | passes |
| mimalloc | duos 256 | split | callback | 200 | 1.982 (1.958–2.008) | 2.006 (1.987–2.018) | 1,593, 1,593, 1,594 | passes |
| mimalloc | duos 256 | tree | inline | 400 | 2.002 (1.976–2.021) | 1.996 (1.966–2.012) | 1,545, 1,548, 1,547 | passes |
| mimalloc | duos 256 | tree | indirect | 400 | 1.983 (1.962–2.010) | 1.998 (1.987–2.020) | 1,545, 1,547, 1,546 | passes |
| mimalloc | duos 256 | tree | callback | 400 | 1.994 (1.981–2.010) | 2.005 (1.985–2.011) | 1,544, 1,544, 1,544 | passes |
| mimalloc | replace 2048 | split | inline | 200,000 | 1.996 (1.946–2.010) | 1.981 (1.959–1.998) | 1,745, 1,746, 1,748 | passes |
| mimalloc | replace 2048 | split | indirect | 200,000 | 2.000 (1.969–2.027) | 1.985 (1.952–2.010) | 1,743, 1,745, 1,746 | passes |
| mimalloc | replace 2048 | split | callback | 200,000 | 1.982 (1.971–2.007) | 2.001 (1.981–2.012) | 1,746, 1,744, 1,746 | passes |
| mimalloc | replace 2048 | tree | inline | 400,000 | 2.001 (1.975–2.029) | 1.998 (1.991–2.010) | 1,602, 1,602, 1,603 | passes |
| mimalloc | replace 2048 | tree | indirect | 400,000 | 2.009 (1.953–2.028) | 2.007 (1.979–2.022) | 1,603, 1,604, 1,602 | passes |
| mimalloc | replace 2048 | tree | callback | 400,000 | 1.994 (1.974–2.018) | 2.004 (1.987–2.025) | 1,601, 1,601, 1,602 | passes |
| mimalloc | shared 2048 | split | inline | 40,000 | 2.001 (1.987–2.009) | 1.990 (1.989–2.003) | 1,744, 1,744, 1,744 | passes |
| mimalloc | shared 2048 | split | indirect | 40,000 | 2.001 (1.996–2.006) | 1.995 (1.990–2.008) | 1,744, 1,744, 1,746 | passes |
| mimalloc | shared 2048 | split | callback | 40,000 | 2.005 (2.002–2.009) | 2.001 (1.989–2.010) | 1,745, 1,745, 1,746 | passes |
| mimalloc | shared 2048 | tree | inline | 400,000 | 2.008 (1.988–2.022) | 2.009 (1.984–2.021) | 1,567, 1,568, 1,566 | passes |
| mimalloc | shared 2048 | tree | indirect | 400,000 | 2.021 (1.988–2.047) | 1.999 (1.963–2.029) | 1,568, 1,568, 1,569 | passes |
| mimalloc | shared 2048 | tree | callback | 400,000 | 1.996 (1.986–2.017) | 2.008 (1.998–2.012) | 1,564, 1,568, 1,566 | passes |

- apart 2048, system: not accepted
- duos 256, system: not accepted
- replace 2048, system: not accepted
- shared 2048, system: accepted
- apart 2048, mimalloc: accepted
- duos 256, mimalloc: accepted
- replace 2048, mimalloc: accepted
- shared 2048, mimalloc: accepted

## Timings of the accepted pairs

Tree over split arrays, for the time of one repeat.

| Allocator | Workload | Call | Tree/split, run 1 | Run 2 | Same file twice, widest | Verdict |
| --- | --- | --- | ---: | ---: | ---: | --- |
| system | shared 2048 | inline | 0.15 (0.08–0.15) | 0.15 (0.08–0.15) | 0.99–1.01 | tree faster |
| system | shared 2048 | indirect | 0.04 (0.04–0.04) | 0.04 (0.04–0.04) | 0.98–1.03 | tree faster |
| system | shared 2048 | callback | 0.05 (0.05–0.05) | 0.05 (0.04–0.06) | 0.99–1.02 | tree faster |
| mimalloc | apart 2048 | inline | 16.31 (10.33–17.06) | 16.33 (10.43–16.88) | 0.98–1.08 | unusable |
| mimalloc | apart 2048 | indirect | 3.88 (3.74–4.15) | 3.89 (3.76–4.21) | 0.99–1.01 | split faster |
| mimalloc | apart 2048 | callback | 2.97 (2.96–3.00) | 2.99 (2.97–3.01) | 0.99–1.02 | split faster |
| mimalloc | duos 256 | inline | 0.57 (0.56–0.59) | 0.58 (0.57–0.58) | 0.98–1.02 | tree faster |
| mimalloc | duos 256 | indirect | 0.46 (0.45–0.47) | 0.46 (0.45–0.47) | 0.99–1.02 | tree faster |
| mimalloc | duos 256 | callback | 0.50 (0.48–0.51) | 0.50 (0.47–0.51) | 0.99–1.01 | tree faster |
| mimalloc | replace 2048 | inline | 0.83 (0.80–0.85) | 0.83 (0.79–0.84) | 0.98–1.02 | tree faster |
| mimalloc | replace 2048 | indirect | 0.86 (0.84–0.86) | 0.86 (0.85–0.87) | 0.99–1.02 | tree faster |
| mimalloc | replace 2048 | callback | 1.07 (1.05–1.08) | 1.06 (1.04–1.07) | 0.99–1.02 | split faster |
| mimalloc | shared 2048 | inline | 0.15 (0.08–0.15) | 0.15 (0.08–0.15) | 0.99–1.01 | tree faster |
| mimalloc | shared 2048 | indirect | 0.04 (0.04–0.04) | 0.04 (0.04–0.04) | 0.97–1.02 | tree faster |
| mimalloc | shared 2048 | callback | 0.05 (0.05–0.06) | 0.05 (0.05–0.06) | 0.99–1.01 | tree faster |
