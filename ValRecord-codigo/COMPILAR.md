# Compilar o ValRecord

`cargo build --release` no Windows, com o Rust instalado. A primeira vez leva alguns minutos: a rede
que tira o ruído do microfone (`terceiros/deep_filter`) é compilada junto.

Para montar o instalador, com o NSIS 3: junte numa pasta o `ValRecord.exe`, o `ffmpeg.exe`,
o `ffmpeg-LICENSE.txt`, o `ffmpeg-captura.patch`, o `supressor-LICENSE.txt` e o `README.md`, e rode
`makensis /DPACOTE=C:\essa\pasta instalador\ValRecord.nsi`.

O `ffmpeg.exe` é o ffmpeg 8.1 com a captura de tela ajustada: cor do monitor
(`saturation`, que pode mudar durante a gravação com `saturation_map`), saída em BT.709
(`output_fmt=nv12`) e a hora exata de cada quadro (`capture_clock`). A mudança está em
`ffmpeg-captura.patch`, sobre o código do FFmpeg n8.1 (https://github.com/FFmpeg/FFmpeg/tree/n8.1), e
a configuração em `ffmpeg-LICENSE.txt`. O instalador leva os dois.

## Testes

`cargo test`, com o `ffmpeg.exe` do app no `PATH`. Com `VALRECORD_CLIPE` apontando para um clipe com
kills (e `VALRECORD_CLIPE_COR` com a saturação dele), os de `tela.rs` e `olho.rs` refazem o clipe em
outros formatos de tela e conferem se as mesmas kills são encontradas. `VALRECORD_VOZ` com um arquivo
f32 mono de 48 kHz grava ao lado dele as versões limpas, para ouvir.

## Código

| Arquivo | Função |
|---|---|
| `partida.rs` | começo, fim, mapa, agente e resultado, pelo diário do jogo |
| `gravador.rs` | captura, encoder da placa e o ciclo da gravação |
| `olho.rs`, `detector.rs` | procuram suas kills, mortes e assistências durante o jogo |
| `montador.rs` | copia as jogadas para o vídeo de destaques enquanto você joga |
| `mp4.rs` | lê e escreve MP4 |
| `app.rs` | biblioteca, clipes, lixeira e limite de espaço |
| `ff.rs` | análise de vídeos antigos, corte, montagem e miniatura |
| `igualar.rs` | converte vídeos de formatos diferentes, para poderem ser emendados |
| `melhores.rs` | etiquetas 3K, 4K e Ace, e as melhores da semana |
| `instalar.rs`, `instalador/` | instalar, atualizar e remover |
| `novidade.rs` | aviso de versão nova pelo GitHub, desligado até haver onde publicar (`PROJETO`) |
| `registro.rs` | diário do próprio app, para achar a causa de um problema |
| `tela.rs` | resolução, proporção e onde fica o kill feed fora do 16:9 |
| `historico.rs` | resultado de cada partida, para as estatísticas |
| `cor.rs` | nível de vibrance da NVIDIA e do vibranceGUI |
| `vertical.rs` | vídeos em pé para TikTok, Shorts e Reels |
| `enviar.rs` | cópias menores, que cabem no Discord e no WhatsApp |
| `audio.rs` | som do jogo e voz do microfone, cada amostra na sua hora |
| `ruido.rs`, `terceiros/deep_filter/` | tiram o ruído da voz do microfone |
| `bandeja.rs`, `atalhos.rs`, `sistema.rs`, `identidade.rs` | ícone, atalhos, janela e integração com o Windows |
| `servidor.rs`, `ui.html` | interface local |

Se uma atualização do jogo mudar o kill feed, ajuste a região e as cores em `detector.rs`.
Se mudar o diário, ajuste `partida.rs`; até lá, a gravação vale a sessão inteira do jogo.
