# DeepFilterNet

O supressor de ruído do microfone. É o DeepFilterNet3, de Hendrik Schröter, versão 0.5.6
(https://github.com/Rikorose/DeepFilterNet), sob as licenças MIT ou Apache 2.0, que estão nesta
pasta. Só veio a parte que roda o modelo: `lib.rs`, `tract.rs` e o `DeepFilterNet3_onnx.tar.gz`.

O que mudou em relação ao original:

- `Cargo.toml` só com o que essas duas partes usam;
- o caminho do modelo em `tract.rs`;
- em `DfTract::process`, um bloco quase mudo passa pela rede como os outros.

O ValRecord também não usa os limites padrão de `RuntimeParams`: com eles a rede pula etapas quando
o ruído é moderado, perde a sequência e abafa a voz. No arquivo de teste do próprio projeto
(`noisy_snr0.wav`), a rede inteira dá 20,0 dB, o valor oficial, e com os limites padrão, 6,9 dB.
