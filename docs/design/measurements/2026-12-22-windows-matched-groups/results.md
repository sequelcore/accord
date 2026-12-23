# Results of the matched groups

What `matched.py` prints from the compressed files, with the rows of the timings
in order. [README.md](README.md) says what it supports.

## Growth: `targets`

| Allocator | Workload | Layout | Call | Repeats | Half to all | All to twice | Page faults at half, all and twice | Verdict |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- |
| system | duos 2048 | split | inline | 4 | 1.527 (1.460–1.613) | 1.698 (1.648–1.820) | 10,740, 10,193, 11,072 | fails |
| system | duos 2048 | split | indirect | 4 | 1.663 (1.625–1.737) | 1.800 (1.758–1.814) | 10,198, 11,070, 11,566 | fails |
| system | duos 2048 | split | callback | 4 | 1.637 (1.572–1.712) | 1.776 (1.746–1.922) | 11,593, 11,183, 11,368 | fails |
| system | duos 2048 | tree | inline | 24 | 2.007 (1.982–2.019) | 2.006 (1.988–2.020) | 2,125, 3,040, 4,881 | passes |
| system | duos 2048 | tree | indirect | 24 | 1.993 (1.976–2.000) | 2.003 (1.993–2.017) | 2,127, 3,040, 4,888 | passes |
| system | duos 2048 | tree | callback | 24 | 2.002 (1.984–2.015) | 1.998 (1.984–2.021) | 2,124, 3,040, 4,848 | passes |
| system | keys 2048 | split | inline | 12,000,000 | 1.999 (1.985–2.018) | 1.996 (1.985–2.030) | 4,336, 1,290, 1,370 | passes |
| system | keys 2048 | split | indirect | 12,000,000 | 2.001 (1.991–2.021) | 1.998 (1.987–2.010) | 2,989, 6,336, 1,363 | passes |
| system | keys 2048 | split | callback | 12,000,000 | 1.997 (1.976–2.007) | 2.013 (1.996–2.028) | 3,811, 1,293, 1,360 | passes |
| system | keys 2048 | tree | inline | 10,000 | 2.008 (1.990–2.017) | 2.002 (1.976–2.020) | 1,243, 1,243, 1,242 | passes |
| system | keys 2048 | tree | indirect | 10,000 | 1.999 (1.986–2.022) | 2.007 (1.995–2.035) | 1,242, 1,242, 1,242 | passes |
| system | keys 2048 | tree | callback | 10,000 | 2.005 (1.993–2.009) | 2.002 (1.991–2.013) | 1,242, 1,240, 1,242 | passes |
| system | small 256 | split | inline | 400 | 2.203 (2.034–2.434) | 2.343 (2.210–2.460) | 2,122, 5,976, 22,412 | fails |
| system | small 256 | split | indirect | 400 | 2.119 (1.997–2.372) | 2.284 (2.084–2.410) | 2,216, 5,528, 21,104 | undecided |
| system | small 256 | split | callback | 400 | 2.150 (2.058–2.335) | 2.164 (2.035–2.487) | 2,440, 6,544, 21,578 | undecided |
| system | small 256 | tree | inline | 400 | 1.999 (1.981–2.015) | 2.008 (1.995–2.028) | 1,198, 1,199, 1,199 | passes |
| system | small 256 | tree | indirect | 400 | 2.011 (1.983–2.030) | 2.004 (1.985–2.026) | 1,197, 1,198, 1,199 | passes |
| system | small 256 | tree | callback | 400 | 1.994 (1.975–2.026) | 1.993 (1.981–2.017) | 1,198, 1,198, 1,198 | passes |
| system | small 2048 | split | inline | 80 | 1.873 (1.847–1.996) | 1.984 (1.959–2.019) | 8,422, 13,401, 22,664 | undecided |
| system | small 2048 | split | indirect | 80 | 1.906 (1.835–1.976) | 2.007 (1.939–2.069) | 8,800, 12,496, 23,366 | undecided |
| system | small 2048 | split | callback | 80 | 1.862 (1.772–1.974) | 1.984 (1.947–2.052) | 8,832, 11,563, 22,946 | undecided |
| system | small 2048 | tree | inline | 80 | 2.014 (1.989–2.033) | 1.990 (1.977–2.007) | 2,367, 3,528, 5,849 | passes |
| system | small 2048 | tree | indirect | 80 | 2.021 (1.997–2.037) | 2.003 (1.975–2.011) | 2,388, 3,531, 5,848 | passes |
| system | small 2048 | tree | callback | 80 | 1.997 (1.988–2.025) | 1.999 (1.985–2.018) | 2,369, 3,530, 5,850 | passes |
| mimalloc | duos 2048 | split | inline | 4 | 1.992 (1.973–2.009) | 1.997 (1.973–2.001) | 1,808, 1,810, 1,822 | passes |
| mimalloc | duos 2048 | split | indirect | 4 | 1.996 (1.988–2.006) | 2.002 (1.984–2.013) | 1,808, 1,809, 1,820 | passes |
| mimalloc | duos 2048 | split | callback | 4 | 2.000 (1.983–2.007) | 1.997 (1.971–2.016) | 1,810, 1,810, 1,820 | passes |
| mimalloc | duos 2048 | tree | inline | 40 | 1.986 (1.976–2.013) | 2.006 (1.992–2.018) | 1,652, 1,653, 1,652 | passes |
| mimalloc | duos 2048 | tree | indirect | 40 | 2.001 (1.989–2.018) | 2.013 (1.993–2.025) | 1,653, 1,654, 1,653 | passes |
| mimalloc | duos 2048 | tree | callback | 40 | 2.003 (1.972–2.020) | 1.990 (1.976–2.032) | 1,650, 1,651, 1,650 | passes |
| mimalloc | keys 2048 | split | inline | 12,000,000 | 2.010 (1.993–2.046) | 1.997 (1.976–2.014) | 1,770, 1,802, 1,877 | passes |
| mimalloc | keys 2048 | split | indirect | 12,000,000 | 2.001 (1.986–2.024) | 2.010 (1.986–2.028) | 1,768, 1,802, 1,878 | passes |
| mimalloc | keys 2048 | split | callback | 12,000,000 | 2.007 (1.993–2.025) | 1.988 (1.982–2.021) | 1,768, 1,804, 1,879 | passes |
| mimalloc | keys 2048 | tree | inline | 10,000 | 2.003 (1.979–2.025) | 2.013 (1.984–2.028) | 1,572, 1,576, 1,577 | passes |
| mimalloc | keys 2048 | tree | indirect | 10,000 | 2.009 (1.986–2.033) | 2.004 (1.978–2.042) | 1,572, 1,577, 1,576 | passes |
| mimalloc | keys 2048 | tree | callback | 10,000 | 2.001 (1.983–2.030) | 1.991 (1.971–2.014) | 1,573, 1,573, 1,574 | passes |
| mimalloc | small 256 | split | inline | 4,000 | 2.003 (1.979–2.029) | 1.988 (1.969–2.012) | 1,585, 1,584, 1,586 | passes |
| mimalloc | small 256 | split | indirect | 4,000 | 2.008 (1.985–2.028) | 1.988 (1.972–2.002) | 1,584, 1,586, 1,584 | passes |
| mimalloc | small 256 | split | callback | 4,000 | 2.011 (1.988–2.046) | 1.989 (1.961–2.023) | 1,585, 1,584, 1,584 | passes |
| mimalloc | small 256 | tree | inline | 2,000 | 1.990 (1.953–2.018) | 2.014 (1.993–2.054) | 1,538, 1,540, 1,538 | passes |
| mimalloc | small 256 | tree | indirect | 2,000 | 1.999 (1.963–2.033) | 2.004 (1.975–2.038) | 1,537, 1,540, 1,538 | passes |
| mimalloc | small 256 | tree | callback | 2,000 | 1.992 (1.980–2.026) | 1.996 (1.977–2.008) | 1,536, 1,537, 1,538 | passes |
| mimalloc | small 2048 | split | inline | 40 | 1.998 (1.967–2.008) | 1.990 (1.981–2.000) | 1,790, 1,791, 1,790 | passes |
| mimalloc | small 2048 | split | indirect | 40 | 1.989 (1.975–1.994) | 1.991 (1.985–2.005) | 1,790, 1,790, 1,791 | passes |
| mimalloc | small 2048 | split | callback | 40 | 1.979 (1.967–1.993) | 1.997 (1.977–2.010) | 1,793, 1,790, 1,792 | passes |
| mimalloc | small 2048 | tree | inline | 40 | 2.020 (1.987–2.035) | 2.007 (1.989–2.022) | 1,586, 1,586, 1,586 | passes |
| mimalloc | small 2048 | tree | indirect | 40 | 2.002 (1.982–2.015) | 1.999 (1.992–2.017) | 1,587, 1,586, 1,586 | passes |
| mimalloc | small 2048 | tree | callback | 40 | 1.994 (1.970–2.038) | 1.999 (1.979–2.015) | 1,585, 1,586, 1,587 | passes |

- duos 2048, system: not accepted
- keys 2048, system: accepted
- small 256, system: not accepted
- small 2048, system: not accepted
- duos 2048, mimalloc: accepted
- keys 2048, mimalloc: accepted
- small 256, mimalloc: accepted
- small 2048, mimalloc: accepted

## Growth: `short`

| Allocator | Workload | Layout | Call | Repeats | Half to all | All to twice | Page faults at half, all and twice | Verdict |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- |
| system | replace 32 | split | inline | 500,000 | 2.006 (1.981–2.040) | 1.971 (1.944–2.026) | 1,198, 1,198, 1,199 | passes |
| system | replace 32 | split | indirect | 500,000 | 1.976 (1.906–2.013) | 1.982 (1.951–2.032) | 1,197, 1,200, 1,200 | passes |
| system | replace 32 | split | callback | 500,000 | 1.978 (1.911–1.993) | 1.991 (1.966–2.006) | 1,199, 1,199, 1,200 | passes |
| system | replace 32 | tree | inline | 400,000 | 1.997 (1.985–2.017) | 1.991 (1.965–2.002) | 1,197, 1,198, 1,198 | passes |
| system | replace 32 | tree | indirect | 400,000 | 1.995 (1.965–2.042) | 1.971 (1.917–2.009) | 1,196, 1,197, 1,196 | passes |
| system | replace 32 | tree | callback | 400,000 | 1.977 (1.951–1.994) | 2.006 (1.986–2.022) | 1,197, 1,197, 1,197 | passes |
| system | replace 256 | split | inline | 500,000 | 1.970 (1.951–2.001) | 1.989 (1.958–2.033) | 1,207, 1,214, 1,211 | passes |
| system | replace 256 | split | indirect | 500,000 | 1.979 (1.925–2.015) | 1.998 (1.963–2.019) | 1,210, 1,214, 1,209 | passes |
| system | replace 256 | split | callback | 500,000 | 1.977 (1.938–1.995) | 1.972 (1.964–1.993) | 1,207, 1,214, 1,212 | passes |
| system | replace 256 | tree | inline | 200,000 | 2.018 (1.999–2.021) | 2.000 (1.984–2.006) | 1,202, 1,202, 1,202 | passes |
| system | replace 256 | tree | indirect | 200,000 | 2.008 (1.987–2.029) | 2.000 (1.985–2.015) | 1,200, 1,201, 1,200 | passes |
| system | replace 256 | tree | callback | 200,000 | 2.006 (1.995–2.033) | 1.992 (1.976–2.021) | 1,201, 1,202, 1,200 | passes |
| system | small 4 | split | inline | 200,000 | 2.001 (1.983–2.017) | 1.998 (1.988–2.014) | 1,196, 1,197, 1,198 | passes |
| system | small 4 | split | indirect | 200,000 | 2.010 (1.999–2.030) | 2.002 (1.992–2.030) | 1,198, 1,198, 1,199 | passes |
| system | small 4 | split | callback | 200,000 | 2.004 (1.992–2.033) | 2.006 (1.993–2.022) | 1,198, 1,196, 1,198 | passes |
| system | small 4 | tree | inline | 200,000 | 1.992 (1.972–2.011) | 2.010 (1.988–2.017) | 1,195, 1,198, 1,196 | passes |
| system | small 4 | tree | indirect | 200,000 | 2.000 (1.972–2.032) | 2.008 (1.969–2.059) | 1,194, 1,196, 1,196 | passes |
| system | small 4 | tree | callback | 200,000 | 2.001 (1.986–2.022) | 1.996 (1.985–2.012) | 1,195, 1,196, 1,197 | passes |
| system | small 32 | split | inline | 20,000 | 1.921 (1.914–1.938) | 1.936 (1.918–1.974) | 1,209, 1,208, 1,206 | passes |
| system | small 32 | split | indirect | 20,000 | 1.941 (1.921–1.963) | 1.950 (1.917–1.973) | 1,208, 1,209, 1,210 | passes |
| system | small 32 | split | callback | 20,000 | 1.944 (1.903–1.969) | 1.951 (1.926–1.982) | 1,208, 1,207, 1,207 | passes |
| system | small 32 | tree | inline | 10,000 | 2.010 (1.987–2.019) | 1.997 (1.992–2.036) | 1,197, 1,198, 1,198 | passes |
| system | small 32 | tree | indirect | 10,000 | 1.995 (1.952–2.026) | 1.992 (1.963–2.040) | 1,195, 1,195, 1,196 | passes |
| system | small 32 | tree | callback | 10,000 | 2.007 (1.996–2.036) | 1.998 (1.985–2.035) | 1,195, 1,196, 1,196 | passes |
| mimalloc | replace 32 | split | inline | 500,000 | 2.017 (1.986–2.034) | 2.003 (1.970–2.015) | 1,555, 1,556, 1,556 | passes |
| mimalloc | replace 32 | split | indirect | 500,000 | 1.984 (1.962–2.013) | 1.989 (1.966–2.025) | 1,556, 1,556, 1,556 | passes |
| mimalloc | replace 32 | split | callback | 500,000 | 2.013 (1.986–2.042) | 2.009 (1.985–2.029) | 1,556, 1,556, 1,556 | passes |
| mimalloc | replace 32 | tree | inline | 500,000 | 1.995 (1.974–2.023) | 2.009 (1.968–2.019) | 1,536, 1,536, 1,536 | passes |
| mimalloc | replace 32 | tree | indirect | 500,000 | 2.007 (1.973–2.042) | 2.001 (1.978–2.040) | 1,536, 1,534, 1,536 | passes |
| mimalloc | replace 32 | tree | callback | 500,000 | 1.984 (1.955–2.022) | 1.995 (1.977–2.021) | 1,536, 1,537, 1,536 | passes |
| mimalloc | replace 256 | split | inline | 500,000 | 1.993 (1.976–2.011) | 1.992 (1.923–2.022) | 1,585, 1,584, 1,590 | passes |
| mimalloc | replace 256 | split | indirect | 500,000 | 1.978 (1.953–2.011) | 1.998 (1.966–2.018) | 1,586, 1,586, 1,590 | passes |
| mimalloc | replace 256 | split | callback | 500,000 | 2.018 (1.994–2.034) | 1.976 (1.956–2.005) | 1,584, 1,585, 1,588 | passes |
| mimalloc | replace 256 | tree | inline | 500,000 | 1.969 (1.929–2.014) | 2.017 (1.944–2.039) | 1,543, 1,542, 1,544 | passes |
| mimalloc | replace 256 | tree | indirect | 500,000 | 1.989 (1.959–2.029) | 1.987 (1.938–2.006) | 1,544, 1,542, 1,544 | passes |
| mimalloc | replace 256 | tree | callback | 500,000 | 1.932 (1.876–2.006) | 1.984 (1.915–2.037) | 1,542, 1,541, 1,542 | undecided |
| mimalloc | small 4 | split | inline | 400,000 | 2.002 (1.983–2.020) | 2.004 (1.998–2.013) | 1,535, 1,536, 1,535 | passes |
| mimalloc | small 4 | split | indirect | 400,000 | 2.017 (2.004–2.029) | 1.997 (1.992–2.013) | 1,534, 1,536, 1,534 | passes |
| mimalloc | small 4 | split | callback | 400,000 | 2.009 (1.973–2.019) | 2.001 (1.983–2.022) | 1,534, 1,537, 1,536 | passes |
| mimalloc | small 4 | tree | inline | 400,000 | 2.010 (1.997–2.036) | 1.995 (1.984–2.018) | 1,535, 1,536, 1,536 | passes |
| mimalloc | small 4 | tree | indirect | 400,000 | 2.000 (1.985–2.024) | 2.003 (1.993–2.025) | 1,535, 1,536, 1,538 | passes |
| mimalloc | small 4 | tree | callback | 400,000 | 2.004 (1.984–2.024) | 2.000 (1.979–2.023) | 1,534, 1,535, 1,534 | passes |
| mimalloc | small 32 | split | inline | 40,000 | 2.015 (1.986–2.033) | 2.004 (1.983–2.032) | 1,554, 1,555, 1,555 | passes |
| mimalloc | small 32 | split | indirect | 40,000 | 1.994 (1.965–2.018) | 2.002 (1.980–2.030) | 1,554, 1,554, 1,556 | passes |
| mimalloc | small 32 | split | callback | 40,000 | 2.008 (1.991–2.021) | 1.991 (1.980–2.003) | 1,553, 1,554, 1,556 | passes |
| mimalloc | small 32 | tree | inline | 40,000 | 2.008 (1.992–2.016) | 2.011 (1.998–2.023) | 1,538, 1,538, 1,538 | passes |
| mimalloc | small 32 | tree | indirect | 40,000 | 2.007 (1.987–2.021) | 2.004 (1.993–2.014) | 1,538, 1,538, 1,538 | passes |
| mimalloc | small 32 | tree | callback | 40,000 | 2.010 (1.986–2.026) | 2.002 (1.979–2.019) | 1,538, 1,534, 1,534 | passes |

- replace 32, system: accepted
- replace 256, system: accepted
- small 4, system: accepted
- small 32, system: accepted
- replace 32, mimalloc: accepted
- replace 256, mimalloc: not accepted
- small 4, mimalloc: accepted
- small 32, mimalloc: accepted

## Growth: `long`

Every configuration is incomplete. The run reached its ninth block of 20. No
growth is given, since the protocol fills in nothing.

## Timings: accepted workloads of `targets`

Tree over split arrays, for the time of one repeat.

| Allocator | Workload | Call | Tree/split, run 1 | Run 2 | Same file twice, widest | Verdict |
| --- | --- | --- | ---: | ---: | ---: | --- |
| system | keys 2048 | inline | 2943.46 (2527.41–3383.94) | 2879.42 (2510.16–3367.49) | 0.98–1.01 | split faster |
| system | keys 2048 | indirect | 2885.95 (2569.05–3392.45) | 2927.77 (2566.08–3355.89) | 0.99–1.01 | split faster |
| system | keys 2048 | callback | 6645.36 (5119.75–6715.33) | 6644.18 (5063.19–6773.26) | 0.99–1.02 | split faster |
| mimalloc | duos 2048 | inline | 0.12 (0.12–0.12) | 0.12 (0.12–0.12) | 0.98–1.01 | tree faster |
| mimalloc | duos 2048 | indirect | 0.09 (0.09–0.09) | 0.09 (0.09–0.10) | 0.99–1.01 | tree faster |
| mimalloc | duos 2048 | callback | 0.10 (0.10–0.10) | 0.10 (0.10–0.10) | 0.98–1.01 | tree faster |
| mimalloc | keys 2048 | inline | 2786.32 (2409.12–3259.67) | 2786.25 (2442.62–3251.83) | 0.98–1.01 | split faster |
| mimalloc | keys 2048 | indirect | 2808.38 (2441.70–3241.97) | 2794.34 (2498.44–3233.18) | 0.99–1.01 | split faster |
| mimalloc | keys 2048 | callback | 6685.34 (5085.02–6792.27) | 6589.58 (5078.94–6743.00) | 0.99–1.02 | split faster |
| mimalloc | small 256 | inline | 1.47 (1.44–1.49) | 1.46 (1.44–1.48) | 0.99–1.03 | split faster |
| mimalloc | small 256 | indirect | 1.39 (1.34–1.43) | 1.37 (1.32–1.44) | 0.99–1.01 | split faster |
| mimalloc | small 256 | callback | 1.95 (1.88–2.00) | 1.94 (1.89–1.99) | 0.99–1.01 | split faster |
| mimalloc | small 2048 | inline | 0.19 (0.18–0.19) | 0.19 (0.18–0.19) | 0.99–1.01 | tree faster |
| mimalloc | small 2048 | indirect | 0.20 (0.20–0.20) | 0.20 (0.20–0.20) | 0.99–1.01 | tree faster |
| mimalloc | small 2048 | callback | 0.27 (0.27–0.27) | 0.27 (0.27–0.27) | 0.99–1.01 | tree faster |

## Timings: accepted workloads of `short`

| Allocator | Workload | Call | Tree/split, run 1 | Run 2 | Same file twice, widest | Verdict |
| --- | --- | --- | ---: | ---: | ---: | --- |
| system | replace 32 | inline | 3.99 (3.93–4.03) | 3.97 (3.87–4.05) | 0.98–1.04 | split faster |
| system | replace 32 | indirect | 3.87 (3.73–3.99) | 3.86 (3.75–4.01) | 0.97–1.03 | split faster |
| system | replace 32 | callback | 3.78 (3.73–3.82) | 3.74 (3.69–3.81) | 0.99–1.03 | split faster |
| system | replace 256 | inline | 7.07 (6.95–7.21) | 7.14 (6.98–7.31) | 0.97–1.02 | split faster |
| system | replace 256 | indirect | 6.56 (6.31–6.70) | 6.64 (6.30–6.76) | 0.98–1.02 | split faster |
| system | replace 256 | callback | 6.55 (6.49–6.61) | 6.53 (6.38–6.65) | 0.98–1.02 | split faster |
| system | small 4 | inline | 0.89 (0.88–0.90) | 0.88 (0.87–0.89) | 0.99–1.01 | tree faster |
| system | small 4 | indirect | 0.87 (0.86–0.88) | 0.87 (0.86–0.88) | 0.99–1.01 | tree faster |
| system | small 4 | callback | 0.91 (0.90–0.93) | 0.91 (0.89–0.92) | 0.99–1.01 | tree faster |
| system | small 32 | inline | 1.95 (1.94–1.98) | 1.96 (1.94–1.98) | 0.99–1.03 | split faster |
| system | small 32 | indirect | 1.91 (1.88–1.93) | 1.89 (1.87–1.92) | 0.99–1.01 | split faster |
| system | small 32 | callback | 2.01 (1.99–2.05) | 2.01 (2.00–2.05) | 0.98–1.02 | split faster |
| mimalloc | replace 32 | inline | 2.78 (2.69–2.85) | 2.76 (2.66–2.88) | 0.97–1.02 | split faster |
| mimalloc | replace 32 | indirect | 2.40 (2.26–2.56) | 2.42 (2.28–2.57) | 0.98–1.01 | split faster |
| mimalloc | replace 32 | callback | 2.81 (2.74–2.84) | 2.78 (2.71–2.85) | 0.99–1.02 | split faster |
| mimalloc | small 4 | inline | 1.15 (1.13–1.19) | 1.15 (1.12–1.18) | 0.98–1.02 | split faster |
| mimalloc | small 4 | indirect | 1.10 (1.06–1.14) | 1.09 (1.07–1.15) | 0.99–1.02 | split faster |
| mimalloc | small 4 | callback | 1.18 (1.14–1.24) | 1.20 (1.15–1.25) | 0.99–1.01 | split faster |
| mimalloc | small 32 | inline | 1.80 (1.78–1.82) | 1.82 (1.80–1.85) | 0.97–1.03 | split faster |
| mimalloc | small 32 | indirect | 1.71 (1.66–1.75) | 1.70 (1.67–1.76) | 0.99–1.02 | split faster |
| mimalloc | small 32 | callback | 1.94 (1.90–2.10) | 1.92 (1.91–2.07) | 0.99–1.01 | split faster |

## Page faults

Whole processes, the median of three runs. The last column is what each repeat
after the first adds, on average up to that count.

| Allocator | Workload | Layout | Call | One repeat | Each repeat more, up to so many repeats |
| --- | --- | --- | --- | ---: | --- |
| system | duos 2048 | split | inline | 9,300 | 944 at 2, 404.3 at 4, 276.6 at 8, 220.5 at 16 |
| system | duos 2048 | split | indirect | 9,303 | 941 at 2, 403.7 at 4, 276.7 at 8, 220.6 at 16 |
| system | duos 2048 | split | callback | 9,302 | 941 at 2, 404 at 4, 276.9 at 8, 220.5 at 16 |
| system | duos 2048 | tree | inline | 1,281 | 75.8 at 6, 76 at 12, 76.22 at 24, 75.55 at 48, 75.11 at 96 |
| system | duos 2048 | tree | indirect | 1,282 | 75.6 at 6, 75.82 at 12, 74.61 at 24, 75.47 at 48, 71.98 at 96 |
| system | duos 2048 | tree | callback | 1,281 | 75.6 at 6, 75.82 at 12, 74.7 at 24, 75.53 at 48, 72 at 96 |
| system | keys 2048 | split | inline | 4,448 | 0.0002277 at 3,000,000, -2.333e-05 at 6,000,000, -0.0002645 at 12,000,000, 2.663e-05 at 24,000,000 |
| system | keys 2048 | split | indirect | 4,450 | 0.000228 at 3,000,000, -2.367e-05 at 6,000,000, -0.0002646 at 12,000,000, 2.667e-05 at 24,000,000 |
| system | keys 2048 | split | callback | 4,450 | 0.000227 at 3,000,000, -2.383e-05 at 6,000,000, -0.0002646 at 12,000,000, 2.658e-05 at 24,000,000 |
| system | keys 2048 | tree | inline | 1,235 | 0.0002 at 5,000, 0.0001 at 10,000, 0.00015 at 20,000, 2.5e-05 at 40,000 |
| system | keys 2048 | tree | indirect | 1,235 | -0.0002 at 5,000, 0.0001 at 10,000, 0 at 20,000, 2.5e-05 at 40,000 |
| system | keys 2048 | tree | callback | 1,237 | 0 at 5,000, -0.0001 at 10,000, 0 at 20,000, -2.5e-05 at 40,000 |
| system | small 256 | split | inline | 1,190 | 1.616 at 100, 3.97 at 200, 13.2 at 400, 19.18 at 800 |
| system | small 256 | split | indirect | 1,194 | 0.8788 at 100, 3.97 at 200, 13.2 at 400, 19.18 at 800 |
| system | small 256 | split | callback | 1,192 | 0.8889 at 100, 3.965 at 200, 13.21 at 400, 19.18 at 800 |
| system | small 256 | tree | inline | 1,192 | -0.0101 at 100, -0.01508 at 200, -0.01003 at 400, 0.003755 at 800 |
| system | small 256 | tree | indirect | 1,191 | 0 at 100, -0.01005 at 200, -0.007519 at 400, 0.002503 at 800 |
| system | small 256 | tree | callback | 1,194 | -0.0101 at 100, -0.01508 at 200, -0.01253 at 400, 0.001252 at 800 |
| system | small 2048 | split | inline | 4,610 | 315.3 at 20, 135.6 at 40, 136.8 at 80, 75.01 at 160, 101.3 at 320 |
| system | small 2048 | split | indirect | 4,614 | 316.1 at 20, 135.6 at 40, 136.7 at 80, 74.87 at 160, 101.3 at 320 |
| system | small 2048 | split | callback | 4,611 | 316.3 at 20, 135.7 at 40, 136.6 at 80, 74.88 at 160, 101.5 at 320 |
| system | small 2048 | tree | inline | 1,231 | 28.95 at 20, 29 at 40, 30.01 at 80, 29.99 at 160, 30 at 320 |
| system | small 2048 | tree | indirect | 1,230 | 29 at 20, 29 at 40, 30.03 at 80, 30 at 160, 29 at 320 |
| system | small 2048 | tree | callback | 1,231 | 29 at 20, 29.05 at 40, 30.03 at 80, 30.01 at 160, 29 at 320 |
| mimalloc | duos 2048 | split | inline | 1,765 | 41 at 2, 14 at 4, 7.429 at 8, 3.2 at 16 |
| mimalloc | duos 2048 | split | indirect | 1,764 | 41 at 2, 14 at 4, 6.857 at 8, 3.267 at 16 |
| mimalloc | duos 2048 | split | callback | 1,766 | 41 at 2, 13 at 4, 6.857 at 8, 3.4 at 16 |
| mimalloc | duos 2048 | tree | inline | 1,612 | 3.889 at 10, 1.789 at 20, 0.9744 at 40, 0.481 at 80, 0.2327 at 160 |
| mimalloc | duos 2048 | tree | indirect | 1,608 | 3.778 at 10, 2.211 at 20, 1 at 40, 0.5063 at 80, 0.2579 at 160 |
| mimalloc | duos 2048 | tree | callback | 1,607 | 3.778 at 10, 2.053 at 20, 0.9744 at 40, 0.4937 at 80, 0.2453 at 160 |
| mimalloc | keys 2048 | split | inline | 1,741 | 1.333e-06 at 3,000,000, 4.333e-06 at 6,000,000, 4.667e-06 at 12,000,000, 5.458e-06 at 24,000,000 |
| mimalloc | keys 2048 | split | indirect | 1,738 | 2e-06 at 3,000,000, 5e-06 at 6,000,000, 5.083e-06 at 12,000,000, 5.583e-06 at 24,000,000 |
| mimalloc | keys 2048 | split | callback | 1,740 | 2.667e-06 at 3,000,000, 4.667e-06 at 6,000,000, 4.917e-06 at 12,000,000, 5.625e-06 at 24,000,000 |
| mimalloc | keys 2048 | tree | inline | 1,566 | 0.0004001 at 5,000, 0.0005001 at 10,000, 0.0002 at 20,000, 0.000175 at 40,000 |
| mimalloc | keys 2048 | tree | indirect | 1,564 | 0.0008002 at 5,000, 0.0005001 at 10,000, 0.0003 at 20,000, 0.000175 at 40,000 |
| mimalloc | keys 2048 | tree | callback | 1,568 | -0.0002 at 5,000, -0.0001 at 10,000, 0.0001 at 20,000, 0 at 40,000 |
| mimalloc | small 256 | split | inline | 1,573 | 0.006006 at 1,000, 0.003002 at 2,000, 0.00125 at 4,000, 0.0007501 at 8,000, 0.0004375 at 16,000 |
| mimalloc | small 256 | split | indirect | 1,574 | 0.002002 at 1,000, 0.001501 at 2,000, 0.0007502 at 4,000, 0.000375 at 8,000, 0.0001875 at 16,000 |
| mimalloc | small 256 | split | callback | 1,574 | 0.004004 at 1,000, 0.002501 at 2,000, 0.00125 at 4,000, 0.0005001 at 8,000, 0.000375 at 16,000 |
| mimalloc | small 256 | tree | inline | 1,528 | 0.006012 at 500, 0.003003 at 1,000, 0.001501 at 2,000, 0.001 at 4,000, 0.000125 at 8,000 |
| mimalloc | small 256 | tree | indirect | 1,527 | 0.01403 at 500, 0.004004 at 1,000, 0.002001 at 2,000, 0.00125 at 4,000, 0.00025 at 8,000 |
| mimalloc | small 256 | tree | callback | 1,526 | 0.01403 at 500, 0.003003 at 1,000, 0.002501 at 2,000, 0.001 at 4,000, 0.00025 at 8,000 |
| mimalloc | small 2048 | split | inline | 1,738 | 5 at 10, 2.632 at 20, 1.231 at 40, 0.6203 at 80, 0.3145 at 160 |
| mimalloc | small 2048 | split | indirect | 1,739 | 4.667 at 10, 2.474 at 20, 1.231 at 40, 0.6076 at 80, 0.3019 at 160 |
| mimalloc | small 2048 | split | callback | 1,740 | 4.889 at 10, 2.526 at 20, 1.231 at 40, 0.6076 at 80, 0.3082 at 160 |
| mimalloc | small 2048 | tree | inline | 1,559 | 2.222 at 10, 1.158 at 20, 0.6154 at 40, 0.3165 at 80, 0.1572 at 160 |
| mimalloc | small 2048 | tree | indirect | 1,559 | 1.889 at 10, 1.158 at 20, 0.6154 at 40, 0.3038 at 80, 0.1635 at 160 |
| mimalloc | small 2048 | tree | callback | 1,559 | 1.778 at 10, 1 at 20, 0.5385 at 40, 0.2911 at 80, 0.1447 at 160 |

## Load

What `matched.py load` printed just before `targets`, on the quiet machine. Its
groups follow each other without a wait, so they start more processes a second
than the check does.

```text
nothing running: median 4.0%, highest 30% of 80 readings
system duos 2048 split: median 20.0%, highest 26% of 6; samples 7%, harness 0.4%; a group 244 ms
system duos 2048 tree: median 16.0%, highest 22% of 6; samples 7%, harness 0.3%; a group 265 ms
system keys 2048 split: median 35%, highest 37% of 3; samples 6%, harness 0.7%; a group 117 ms
system keys 2048 tree: median 15%, highest 21% of 5; samples 7%, harness 0.6%; a group 218 ms
system small 256 split: median 15.0%, highest 21% of 4; samples 7%, harness 0.4%; a group 174 ms
system small 256 tree: median 17.0%, highest 20% of 4; samples 7%, harness 0.7%; a group 148 ms
system small 2048 split: median 16%, highest 27% of 11; samples 8%, harness 0.3%; a group 447 ms
system small 2048 tree: median 14.5%, highest 21% of 8; samples 8%, harness 0.2%; a group 363 ms
mimalloc duos 2048 split: median 17.0%, highest 24% of 6; samples 7%, harness 0.5%; a group 237 ms
mimalloc duos 2048 tree: median 13%, highest 15% of 7; samples 7%, harness 0.5%; a group 282 ms
mimalloc keys 2048 split: median 26%, highest 29% of 3; samples 6%, harness 1.2%; a group 123 ms
mimalloc keys 2048 tree: median 27%, highest 34% of 5; samples 7%, harness 0.6%; a group 221 ms
mimalloc small 256 split: median 15.0%, highest 22% of 6; samples 8%, harness 0.3%; a group 251 ms
mimalloc small 256 tree: median 15%, highest 26% of 5; samples 8%, harness 0.5%; a group 199 ms
mimalloc small 2048 split: median 17%, highest 21% of 7; samples 7%, harness 0.1%; a group 307 ms
mimalloc small 2048 tree: median 18%, highest 26% of 3; samples 6%, harness 0.9%; a group 97 ms
```
