# ValRecord

Grava suas partidas de Valorant em 1080p60 pela placa de vídeo. Quando a partida
termina, o vídeo com as suas kills já está pronto.

## Instalar

Abra o `ValRecord-Instalador.exe`. Se aparecer a tela "O Windows protegeu o computador",
clique em "Mais informações" e em "Executar assim mesmo". Ela aparece porque o instalador
não tem assinatura digital, que é paga.

O programa fica no menu Iniciar, só para o seu usuário e sem pedir senha de administrador.

- Atualizar: abra o instalador da versão nova. Ele encerra a que estiver aberta e troca os
  arquivos, com os mesmos vídeos e ajustes. Durante uma partida, ele pede para esperar.
- Versões antigas, de quando o app era só uma pasta: o instalador as encontra, mostra onde
  estão e se oferece para apagar.
- Remover: nas configurações do Windows, em aplicativos instalados. Os vídeos nunca são
  apagados. Os ajustes e as marcações das kills, só se você pedir.

## Usar

Jogue em 16:9. "Tela cheia em janela" é o modo mais seguro para a captura.

A gravação começa com a partida e termina com ela. Menus e treino ficam de fora.

Fechar a janela não encerra o app: ele fica nos ícones ocultos, ao lado do relógio.
Para fechar de vez, use o botão de desligar no canto da janela, ou o botão direito no
ícone e "Encerrar".

## Assistir

Em cima da barra do vídeo há um marcador para cada jogada, com o número de kills quando
são duas ou mais. Um clique já toca, desde 4 segundos antes da primeira. Passe o mouse
para ver quem foi. Os riscos vermelhos na barra são as suas mortes.

- Espaço pausa. As setas ← e → vão de jogada em jogada. F abre em tela cheia.
- "Lista" mostra todos os momentos, round por round.
- O botão da pasta, no cartão ou dentro do vídeo, abre o Explorer com o arquivo selecionado.

## Clipes

- Quando a partida termina, cada jogada com 2 kills ou mais vira um clipe, na aba Clipes. As
  kills do mesmo round ficam no mesmo clipe. O mínimo de kills muda em Ajustes.
- Na primeira vez que a 1.0 abre, ela também faz os clipes das partidas dos últimos 7 dias.
- "Adicionar clipe" escolhe um trecho qualquer. O mesmo botão, ou Enter, salva. I e O marcam o
  começo e o fim, e a roda do mouse aproxima a barra.
- Na aba Clipes, selecione vários e use "Juntar em um vídeo".

Cortar não recodifica nada: leva menos de um segundo e não perde qualidade.

## As melhores jogadas

- Os vídeos ganham as etiquetas 3K, 4K e Ace, pelas suas kills em cada round. Os botões ao
  lado da pesquisa filtram por elas, e o vídeo já abre na jogada.
- As melhores da semana ficam num vídeo só, de segunda a domingo, que cresce a cada partida:
  entram as suas jogadas de 3 kills ou mais no mesmo round ou, se não teve nenhuma, a melhor
  dupla. O que entrou não sai, nem se você apagar o vídeo daquela partida. Em Ajustes dá para
  escolher quais jogadas entram, ou desligar.

## Atalhos durante o jogo

- Alt+B marca o momento. Ele entra nos destaques mesmo sem kill.
- Alt+F7 começa ou para a gravação.

Se o Insights estiver aberto, ele pode ocupar os mesmos atalhos.

## Como fica pronto na hora

- O ValRecord lê o diário (log) que o próprio Valorant escreve em
  `%LOCALAPPDATA%\VALORANT\Saved\Logs` para saber quando a partida começa e termina,
  o mapa, o agente e o resultado. Nada é lido da memória do jogo nem colocado nele.
- A placa entrega o vídeo em pedaços de 1 segundo. De cada um, um só quadro é olhado
  para achar as linhas do kill feed com a sua moldura amarela.
- Achou uma kill, o trecho é copiado da memória para o vídeo de destaques. No fim da
  partida não falta processar nada.
- O vibrance da NVIDIA (ou do vibranceGUI) é aplicado na própria captura, pela placa,
  e a cor é gravada em BT.709, o padrão que todos os players mostram do mesmo jeito.
- O som é só o do jogo, no volume cheio. Cada pacote de som e cada quadro levam a hora do
  mesmo relógio do Windows, e por isso os dois ficam juntos do começo ao fim.

Se faltar luz no meio, o arquivo continua válido até a última jogada, e volta à lista
quando o app abrir de novo.

## Se algo falhar

O app anota o que fez em `%LOCALAPPDATA%\ValRecord\registro.log`: quando a partida
começou e terminou, a cor lida, o tipo de captura e de som e os erros. Nenhum nome de jogador
entra nesse arquivo.

## Acertar a cor

Em Ajustes, "Cor da gravação", há três opções: automática (igual ao seu monitor, com o vibrance),
ajustada por você e original do jogo (sem ele). A troca vale na hora, até no meio de uma partida.
Os vídeos já gravados não mudam.

Um print nunca mostra o vibrance: a placa só o aplica depois, no caminho até o monitor.
Por isso, compare a gravação com o jogo aberto, e não com um print. Se ainda houver
diferença, arraste a intensidade: a prévia muda na hora.

## Aparência e lixeira

Em Ajustes, "Aparência", há 12 temas de cores, com prévia. A troca é na hora.

O que você apaga vai para a lixeira do app e pode ser restaurado. O prazo, de 7 dias, muda em
Ajustes, "Armazenamento", e com 0 não há prazo.

## Medir o FPS

O painel da direita mostra o FPS médio de cada partida, medido pelo próprio Valorant.
Para comparar com e sem o ValRecord, use várias partidas no mesmo mapa: a variação
normal entre duas partidas costuma passar de 1%.

## Compilar

`cargo build --release` no Windows, com o Rust instalado.

Para montar o instalador, com o NSIS 3: junte numa pasta o `ValRecord.exe`, o `ffmpeg.exe`,
o `ffmpeg-LICENSE.txt` e este arquivo, e rode
`makensis /DPACOTE=C:\essa\pasta instalador\ValRecord.nsi`.

O `ffmpeg.exe` é o ffmpeg 8.1 com a captura de tela ajustada: cor do monitor
(`saturation`, que pode mudar durante a gravação com `saturation_map`), saída em BT.709
(`output_fmt=nv12`) e a hora exata de cada quadro (`capture_clock`). A mudança está em `ffmpeg-captura.patch`, e a configuração em
`ffmpeg-LICENSE.txt`.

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
| `registro.rs` | diário do próprio app, para achar a causa de um problema |
| `cor.rs` | nível de vibrance da NVIDIA e do vibranceGUI |
| `audio.rs` | som do jogo, cada amostra na sua hora |
| `bandeja.rs`, `atalhos.rs`, `sistema.rs`, `identidade.rs` | ícone, atalhos, janela e integração com o Windows |
| `servidor.rs`, `ui.html` | interface local |

Se uma atualização do jogo mudar o kill feed, ajuste a região e as cores em `detector.rs`.
Se mudar o diário, ajuste `partida.rs`; até lá, a gravação vale a sessão inteira do jogo.
