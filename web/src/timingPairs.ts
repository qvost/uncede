// Milliseconds from the two native-comparison CSVs accompanying Figure 2.
export const timingPairs = {
  root: [
    { pair: 1, elapsed: [5248.95472, 6415.346909], cpu: [2713.024, 2634.247] },
    { pair: 2, elapsed: [6519.771557, 7046.132086], cpu: [2620.497, 2647.152] },
    { pair: 3, elapsed: [6396.19782, 6003.212284], cpu: [2653.868, 2560.019] },
    { pair: 4, elapsed: [6346.264419, 5070.738827], cpu: [2968.987, 2581.892] },
    { pair: 5, elapsed: [6252.90321, 7376.123521], cpu: [2877.099, 2544.459] },
  ],
  tmpfs: [
    { pair: 1, elapsed: [5313.437107, 5439.21506], cpu: [2945.555, 2980.276] },
    { pair: 2, elapsed: [6178.721111, 5477.506644], cpu: [3498.795, 2998.983] },
    { pair: 3, elapsed: [5615.0663, 5554.558518], cpu: [3093.452, 3037.227] },
    { pair: 4, elapsed: [5379.917488, 5406.194782], cpu: [2963.246, 2891.965] },
    { pair: 5, elapsed: [5491.948162, 5404.344329], cpu: [3053.681, 2900.496] },
  ],
} as const
