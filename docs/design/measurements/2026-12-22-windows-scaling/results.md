# Growth of the other workloads

What `scaling.py judge others.csv.gz others` prints. Each growth is a median with
its 95% interval. [README.md](README.md) says what it supports.

| Allocator | Workload | Layout | Call | Half to all | All to twice | Verdict |
| --- | --- | --- | --- | ---: | ---: | --- |
| system | small 4 | split | inline | 2.019 (2.007–2.099) | 1.997 (1.914–2.084) | passes |
| system | small 4 | split | indirect | 2.039 (1.877–2.050) | 2.023 (1.936–2.091) | undecided |
| system | small 4 | split | callback | 1.985 (1.511–2.742) | 2.036 (1.960–2.879) | undecided |
| system | small 4 | tree | inline | 2.038 (2.033–2.061) | 1.986 (1.929–2.045) | passes |
| system | small 4 | tree | indirect | 2.013 (1.838–2.097) | 2.018 (1.928–2.069) | undecided |
| system | small 4 | tree | callback | 2.013 (1.974–2.056) | 2.041 (2.019–2.154) | undecided |
| system | small 32 | split | inline | 1.974 (1.884–2.044) | 1.941 (1.892–2.062) | undecided |
| system | small 32 | split | indirect | 1.949 (1.921–1.982) | 1.967 (1.960–2.074) | passes |
| system | small 32 | split | callback | 1.900 (1.770–2.005) | 1.951 (1.886–2.071) | undecided |
| system | small 32 | tree | inline | 2.018 (1.885–2.054) | 2.057 (1.983–2.113) | undecided |
| system | small 32 | tree | indirect | 2.007 (1.979–2.045) | 2.013 (1.988–2.092) | passes |
| system | small 32 | tree | callback | 1.984 (1.861–2.111) | 2.008 (1.895–2.208) | undecided |
| system | small 256 | split | inline | 2.060 (1.922–2.458) | 1.904 (1.742–2.101) | undecided |
| system | small 256 | split | indirect | 2.225 (1.536–3.051) | 1.857 (1.724–2.100) | undecided |
| system | small 256 | split | callback | 2.621 (2.311–2.910) | 1.927 (1.804–2.126) | fails |
| system | small 256 | tree | inline | 2.005 (1.950–2.032) | 2.025 (1.958–2.039) | passes |
| system | small 256 | tree | indirect | 1.995 (1.923–2.039) | 2.006 (1.956–2.054) | passes |
| system | small 256 | tree | callback | 2.026 (1.909–2.049) | 1.989 (1.920–2.223) | undecided |
| system | replace 32 | split | inline | 1.927 (1.888–2.008) | 2.008 (1.920–2.122) | undecided |
| system | replace 32 | split | indirect | 2.021 (1.940–2.050) | 1.940 (1.841–2.024) | undecided |
| system | replace 32 | split | callback | 1.969 (1.879–2.005) | 1.984 (1.962–2.079) | undecided |
| system | replace 32 | tree | inline | 1.958 (1.948–2.042) | 1.961 (1.938–2.277) | undecided |
| system | replace 32 | tree | indirect | 1.988 (1.947–2.037) | 1.977 (1.954–2.093) | passes |
| system | replace 32 | tree | callback | 2.015 (1.941–2.047) | 2.005 (1.910–2.102) | undecided |
| system | replace 256 | split | inline | 2.059 (1.977–2.095) | 1.983 (1.941–2.107) | undecided |
| system | replace 256 | split | indirect | 2.004 (1.967–2.050) | 1.992 (1.926–2.086) | passes |
| system | replace 256 | split | callback | 1.994 (1.882–2.076) | 2.017 (1.935–2.115) | undecided |
| system | replace 256 | tree | inline | 2.010 (1.996–2.026) | 1.972 (1.961–2.008) | passes |
| system | replace 256 | tree | indirect | 2.009 (1.904–2.025) | 1.983 (1.970–2.025) | passes |
| system | replace 256 | tree | callback | 2.003 (1.581–2.039) | 1.998 (1.941–2.062) | undecided |
| system | replace 2048 | split | inline | 1.984 (1.778–2.165) | 2.043 (1.757–3.029) | undecided |
| system | replace 2048 | split | indirect | 1.932 (0.718–2.712) | 1.919 (1.504–3.207) | undecided |
| system | replace 2048 | split | callback | 2.223 (0.681–2.522) | 2.078 (1.583–2.963) | undecided |
| system | replace 2048 | tree | inline | 1.991 (1.972–2.018) | 2.051 (2.030–2.067) | passes |
| system | replace 2048 | tree | indirect | 2.039 (1.998–2.051) | 2.030 (1.991–2.042) | passes |
| system | replace 2048 | tree | callback | 2.004 (1.967–2.105) | 2.019 (1.938–2.088) | undecided |
| system | duos 256 | split | inline | 2.111 (2.010–2.316) | 2.132 (1.881–2.215) | undecided |
| system | duos 256 | split | indirect | 2.092 (1.996–2.226) | 2.057 (1.874–2.424) | undecided |
| system | duos 256 | split | callback | 2.044 (1.887–2.188) | 2.047 (1.892–2.278) | undecided |
| system | duos 256 | tree | inline | 2.008 (1.974–2.086) | 2.022 (2.006–2.048) | passes |
| system | duos 256 | tree | indirect | 2.012 (1.891–2.042) | 1.988 (1.934–2.047) | undecided |
| system | duos 256 | tree | callback | 2.024 (1.999–2.042) | 2.046 (2.025–2.391) | undecided |
| system | duos 2048 | split | inline | 1.781 (1.676–1.892) | 1.908 (1.818–1.929) | fails |
| system | duos 2048 | split | indirect | 1.829 (1.719–1.919) | 1.955 (1.904–2.006) | undecided |
| system | duos 2048 | split | callback | 1.943 (1.662–2.081) | 1.972 (1.808–2.045) | undecided |
| system | duos 2048 | tree | inline | 1.965 (1.943–1.995) | 2.018 (1.974–2.149) | undecided |
| system | duos 2048 | tree | indirect | 2.001 (1.912–2.011) | 2.026 (2.004–2.049) | passes |
| system | duos 2048 | tree | callback | 1.996 (1.974–2.017) | 2.013 (1.953–2.035) | passes |
| system | apart 2048 | split | inline | 2.009 (1.873–2.017) | 2.026 (1.983–2.076) | undecided |
| system | apart 2048 | split | indirect | 2.001 (1.895–2.564) | 2.001 (1.563–2.017) | undecided |
| system | apart 2048 | split | callback | 2.003 (1.996–2.027) | 2.003 (1.964–2.013) | passes |
| system | apart 2048 | tree | inline | 2.113 (1.872–2.280) | 1.895 (1.796–2.021) | undecided |
| system | apart 2048 | tree | indirect | 2.007 (1.827–2.116) | 2.062 (1.838–2.099) | undecided |
| system | apart 2048 | tree | callback | 1.945 (1.856–2.101) | 2.095 (1.975–2.125) | undecided |
| system | shared 2048 | split | inline | 1.993 (1.956–2.015) | 2.001 (1.951–2.429) | undecided |
| system | shared 2048 | split | indirect | 1.998 (1.980–2.052) | 2.001 (1.961–2.011) | passes |
| system | shared 2048 | split | callback | 2.004 (1.979–2.029) | 1.982 (1.894–2.006) | undecided |
| system | shared 2048 | tree | inline | 2.013 (1.949–2.104) | 2.026 (1.899–2.094) | undecided |
| system | shared 2048 | tree | indirect | 2.025 (1.893–2.048) | 2.002 (1.903–2.073) | undecided |
| system | shared 2048 | tree | callback | 2.012 (1.968–2.093) | 1.991 (1.927–2.069) | passes |
| mimalloc | small 4 | split | inline | 1.997 (1.983–2.031) | 2.012 (1.989–2.033) | passes |
| mimalloc | small 4 | split | indirect | 2.014 (2.003–2.107) | 1.977 (1.877–2.058) | undecided |
| mimalloc | small 4 | split | callback | 1.996 (1.960–2.156) | 2.041 (1.963–2.102) | undecided |
| mimalloc | small 4 | tree | inline | 2.011 (1.971–2.079) | 2.019 (1.980–2.045) | passes |
| mimalloc | small 4 | tree | indirect | 1.999 (1.903–2.003) | 2.030 (1.993–2.054) | passes |
| mimalloc | small 4 | tree | callback | 2.007 (1.950–2.020) | 2.038 (2.012–2.118) | undecided |
| mimalloc | small 32 | split | inline | 1.995 (1.285–2.084) | 2.015 (1.911–2.025) | undecided |
| mimalloc | small 32 | split | indirect | 1.985 (1.892–2.007) | 2.049 (2.019–2.065) | undecided |
| mimalloc | small 32 | split | callback | 1.991 (1.979–2.050) | 2.016 (1.940–2.424) | undecided |
| mimalloc | small 32 | tree | inline | 2.000 (1.908–2.039) | 2.055 (2.039–2.246) | undecided |
| mimalloc | small 32 | tree | indirect | 2.029 (1.975–2.058) | 2.057 (2.034–2.521) | undecided |
| mimalloc | small 32 | tree | callback | 2.007 (1.994–2.119) | 2.001 (1.927–2.041) | undecided |
| mimalloc | small 256 | split | inline | 1.978 (1.935–2.011) | 2.031 (1.966–2.203) | undecided |
| mimalloc | small 256 | split | indirect | 1.990 (1.947–2.007) | 2.007 (1.969–2.048) | passes |
| mimalloc | small 256 | split | callback | 1.967 (1.943–2.029) | 2.011 (1.886–2.078) | undecided |
| mimalloc | small 256 | tree | inline | 2.016 (1.889–2.065) | 2.036 (1.990–2.115) | undecided |
| mimalloc | small 256 | tree | indirect | 2.040 (1.988–2.080) | 2.051 (1.986–2.146) | undecided |
| mimalloc | small 256 | tree | callback | 2.020 (1.994–2.042) | 2.038 (1.841–2.084) | undecided |
| mimalloc | replace 32 | split | inline | 1.958 (1.902–1.991) | 2.033 (1.993–2.070) | passes |
| mimalloc | replace 32 | split | indirect | 1.969 (1.923–2.050) | 2.009 (1.942–2.124) | undecided |
| mimalloc | replace 32 | split | callback | 1.988 (1.917–2.130) | 1.997 (1.892–2.005) | undecided |
| mimalloc | replace 32 | tree | inline | 1.992 (1.984–2.175) | 1.989 (1.854–2.081) | undecided |
| mimalloc | replace 32 | tree | indirect | 1.987 (1.889–2.250) | 1.957 (1.828–2.162) | undecided |
| mimalloc | replace 32 | tree | callback | 1.979 (1.873–2.062) | 2.042 (1.981–2.120) | undecided |
| mimalloc | replace 256 | split | inline | 2.000 (1.959–2.008) | 1.978 (1.956–2.025) | passes |
| mimalloc | replace 256 | split | indirect | 1.937 (1.895–2.100) | 2.004 (1.796–2.015) | undecided |
| mimalloc | replace 256 | split | callback | 1.993 (1.975–2.040) | 1.969 (1.894–2.005) | undecided |
| mimalloc | replace 256 | tree | inline | 2.022 (1.954–2.072) | 2.045 (2.000–2.057) | passes |
| mimalloc | replace 256 | tree | indirect | 1.987 (1.954–2.062) | 2.060 (1.971–2.191) | undecided |
| mimalloc | replace 256 | tree | callback | 1.940 (1.867–2.201) | 2.084 (1.814–2.238) | undecided |
| mimalloc | replace 2048 | split | inline | 1.998 (1.932–2.076) | 1.994 (1.872–2.055) | undecided |
| mimalloc | replace 2048 | split | indirect | 1.993 (1.925–2.031) | 2.000 (1.997–2.036) | passes |
| mimalloc | replace 2048 | split | callback | 1.941 (1.888–2.014) | 1.982 (1.967–2.028) | undecided |
| mimalloc | replace 2048 | tree | inline | 2.006 (1.980–2.043) | 1.997 (1.944–2.056) | passes |
| mimalloc | replace 2048 | tree | indirect | 1.995 (1.966–2.013) | 2.011 (1.992–2.069) | passes |
| mimalloc | replace 2048 | tree | callback | 1.999 (1.933–2.086) | 1.998 (1.967–2.052) | passes |
| mimalloc | duos 256 | split | inline | 2.061 (1.965–2.092) | 1.997 (1.940–2.045) | passes |
| mimalloc | duos 256 | split | indirect | 2.002 (1.977–2.042) | 1.975 (1.941–2.032) | passes |
| mimalloc | duos 256 | split | callback | 2.005 (1.924–2.075) | 2.012 (1.934–2.120) | undecided |
| mimalloc | duos 256 | tree | inline | 1.991 (1.980–2.006) | 2.028 (1.985–2.060) | passes |
| mimalloc | duos 256 | tree | indirect | 2.091 (1.995–2.304) | 1.969 (1.752–2.028) | undecided |
| mimalloc | duos 256 | tree | callback | 2.020 (1.963–2.089) | 1.983 (1.949–2.048) | passes |
| mimalloc | duos 2048 | split | inline | 1.968 (1.895–2.121) | 1.992 (1.928–2.072) | undecided |
| mimalloc | duos 2048 | split | indirect | 2.013 (1.930–2.039) | 2.006 (1.967–2.033) | passes |
| mimalloc | duos 2048 | split | callback | 2.001 (1.772–2.135) | 2.079 (1.946–2.104) | undecided |
| mimalloc | duos 2048 | tree | inline | 1.990 (1.978–2.019) | 2.043 (1.972–2.076) | passes |
| mimalloc | duos 2048 | tree | indirect | 1.961 (1.942–1.973) | 2.024 (1.986–2.063) | passes |
| mimalloc | duos 2048 | tree | callback | 1.994 (1.954–2.014) | 2.008 (1.969–2.113) | undecided |
| mimalloc | apart 2048 | split | inline | 2.003 (1.964–2.081) | 2.000 (1.904–2.048) | passes |
| mimalloc | apart 2048 | split | indirect | 2.012 (1.971–2.098) | 2.000 (1.918–2.036) | passes |
| mimalloc | apart 2048 | split | callback | 2.013 (1.999–2.033) | 2.004 (1.982–2.032) | passes |
| mimalloc | apart 2048 | tree | inline | 2.021 (1.950–2.102) | 1.978 (1.903–2.024) | undecided |
| mimalloc | apart 2048 | tree | indirect | 1.953 (1.935–2.025) | 1.991 (1.977–2.020) | passes |
| mimalloc | apart 2048 | tree | callback | 2.002 (1.937–2.025) | 2.005 (1.924–2.097) | passes |
| mimalloc | shared 2048 | split | inline | 2.040 (1.960–2.103) | 1.982 (1.876–2.041) | undecided |
| mimalloc | shared 2048 | split | indirect | 1.981 (1.956–2.007) | 1.999 (1.981–2.011) | passes |
| mimalloc | shared 2048 | split | callback | 2.009 (1.986–2.042) | 1.999 (1.970–2.035) | passes |
| mimalloc | shared 2048 | tree | inline | 1.926 (1.890–1.984) | 2.029 (1.998–2.048) | undecided |
| mimalloc | shared 2048 | tree | indirect | 2.011 (1.945–2.114) | 1.985 (1.862–2.101) | undecided |
| mimalloc | shared 2048 | tree | callback | 2.008 (1.980–2.103) | 2.008 (1.916–2.135) | undecided |

- small 4, system: not accepted
- small 32, system: not accepted
- small 256, system: not accepted
- replace 32, system: not accepted
- replace 256, system: not accepted
- replace 2048, system: not accepted
- duos 256, system: not accepted
- duos 2048, system: not accepted
- apart 2048, system: not accepted
- shared 2048, system: not accepted
- small 4, mimalloc: not accepted
- small 32, mimalloc: not accepted
- small 256, mimalloc: not accepted
- replace 32, mimalloc: not accepted
- replace 256, mimalloc: not accepted
- replace 2048, mimalloc: not accepted
- duos 256, mimalloc: not accepted
- duos 2048, mimalloc: not accepted
- apart 2048, mimalloc: not accepted
- shared 2048, mimalloc: not accepted
