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

O app precisa estar aberto quando a partida começa. Para não esquecer, ligue em Ajustes, "Geral",
"Iniciar com o Windows": ele abre em segundo plano, só com o ícone ao lado do relógio. Essa opção
vem desligada.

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
- "Vertical" refaz o vídeo em pé, em 1080x1920, pronto para TikTok, YouTube Shorts e Instagram
  Reels: com a mira grande e as kills em cima, ou com a tela inteira. O original não muda, e o
  novo fica na pasta Verticais. Durante uma gravação ele espera, para não mexer no seu FPS.
- "Enviar" faz uma cópia menor, que cabe no Discord sem assinatura (20 MB) ou no WhatsApp (64 MB).
  Quanto mais longo o vídeo, menor a qualidade: no Discord cabem até uns 3 minutos, e no WhatsApp,
  uns 11. A cópia fica na pasta "Para enviar", e o original não muda.
- Na aba Clipes, selecione vários e use "Juntar em um vídeo".

Cortar não recodifica nada: leva menos de um segundo e não perde qualidade.

## As melhores jogadas

- Os vídeos ganham as etiquetas 3K, 4K e Ace, pelas suas kills em cada round. Os botões ao
  lado da pesquisa filtram por elas, e o vídeo já abre na jogada.
- As melhores da semana ficam num vídeo só, de segunda a domingo, que cresce a cada partida:
  entram as suas jogadas de 3 kills ou mais no mesmo round ou, se não teve nenhuma, a melhor
  dupla. O que entrou não sai, nem se você apagar o vídeo daquela partida. Em Ajustes dá para
  escolher quais jogadas entram, ou desligar.

## Estatísticas

Na aba Estatísticas ficam as vitórias, o K/D, a média de kills, mortes e assistências e o FPS
médio, por mapa e por agente. Dá para escolher o período e o modo. Só entram as partidas gravadas
pelo ValRecord, e apagar um vídeo não muda os números. Eles ficam em
`%LOCALAPPDATA%\ValRecord\partidas.json`.

## Resolução, FPS e formato da tela

Em Ajustes > Gravação. Sem mexer em nada, o vídeo sai em 1080p a 60 FPS.

- 1440p só vale se o jogo estiver em 1440p ou mais. Ocupa uns 60% a mais.
- 120 quadros por segundo ocupam uns 50% a mais e exigem mais da placa de vídeo. Se o seu FPS cair
  durante o jogo, volte para 60.
- Para quem joga em 4:3, 16:10 ou ultralargo, o vídeo pode ter barras pretas, ficar no formato do
  jogo ou ser esticado. O app procura o kill feed nos lugares onde ele pode estar. Isso ainda é
  experimental: confira se as suas kills foram encontradas.
- Se a gravação cair duas vezes na mesma partida, ela volta em 1080p a 60, que exige menos.
- Vídeos com resolução ou FPS diferentes podem ser juntados, mas aí todos viram 1080p a 60.

## Atalhos durante o jogo

- Alt+B marca o momento. Ele entra nos destaques mesmo sem kill.
- Alt+F7 começa ou para a gravação.

Para trocar, vá em Ajustes, "Atalhos", clique na combinação e aperte a nova. Se outro programa já
a usa, como o Insights, o app avisa e a anterior continua valendo.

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
- O som é só o do jogo, no volume cheio. Se você escolher um microfone em Ajustes > Som, a
  sua voz entra junto. Para editar, "Voz também em faixa separada" guarda mais duas faixas: uma só
  com o jogo e outra só com a voz. A primeira continua com tudo, e é a que os players tocam. As
  versões para enviar e as verticais levam só ela. Cada pacote de som e cada quadro levam a hora do
  mesmo relógio do Windows, e por isso os dois ficam juntos do começo ao fim.
- "Tirar o ruído", em Ajustes > Som, limpa ventoinha, chiado, teclado e conversa ao fundo da sua
  voz, sem tocar no som do jogo. No Normal o ruído fica bem baixo e a voz quase não muda; no
  Forte ele some quase todo, e a voz pode mudar um pouco. É uma rede neural (DeepFilterNet3) que roda no seu
  processador: nada sai do PC. Se ela falhar ou o PC não der conta, a voz segue gravada como veio.

Se faltar luz no meio, o arquivo continua válido até a última jogada, e volta à lista
quando o app abrir de novo.

## Se algo falhar

O app anota o que fez em `%LOCALAPPDATA%\ValRecord\registro.log`: quando a partida
começou e terminou, a cor lida, o tipo de captura e de som e os erros. Se a gravação cair no
meio da partida, ele tenta de novo e guarda o motivo em `ultima-queda.log`, na mesma pasta. Nenhum nome de jogador
entra nesse arquivo.

## Acertar a cor

Em Ajustes, "Cor da gravação", há três opções: automática (igual ao seu monitor, com o vibrance),
ajustada por você e original do jogo (sem ele). A troca vale na hora, até no meio de uma partida.
Os vídeos já gravados não mudam.

Um print nunca mostra o vibrance: a placa só o aplica depois, no caminho até o monitor.
Por isso, compare a gravação com o jogo aberto, e não com um print. Se ainda houver
diferença, arraste a intensidade: a prévia muda na hora.

## Espaço em disco

**Os vídeos podem ocupar até 50 GB. Quando passam disso, o app apaga sozinho, para sempre**, nesta
ordem:

1. o que está na lixeira do app;
2. as partidas inteiras, da mais antiga para a mais nova.

Destaques, clipes e o que você marcou como favorito ficam. A partida mais recente também.

Para guardar uma partida inteira, marque-a com a estrela. Em Ajustes, "Armazenamento", dá para mudar
o limite (0 é sem limite), incluir destaques e clipes antigos na limpeza ou não apagar nada.

## Aparência e lixeira

Em Ajustes, "Aparência", há 12 temas de cores, com prévia. A troca é na hora.

O que você apaga vai para a lixeira do app e pode ser restaurado. O prazo, de 7 dias, muda em
Ajustes, "Armazenamento", e com 0 não há prazo.

## Medir o FPS

O painel da direita mostra o FPS médio de cada partida, medido pelo próprio Valorant.
Para comparar com e sem o ValRecord, use várias partidas no mesmo mapa: a variação
normal entre duas partidas costuma passar de 1%.

## Código-fonte e licenças

Esta é uma versão modificada do ValRecord. O projeto original está em
https://github.com/vicentx5/ValRecord, e pode não ter tudo o que este guia descreve.

O `ffmpeg.exe` que vem junto é software livre, sob a GPL versão 3, e foi modificado. A licença e a
configuração usada estão em `ffmpeg-LICENSE.txt`, e a modificação inteira, em `ffmpeg-captura.patch`,
na pasta do programa. Ela se aplica ao código original do FFmpeg n8.1:
https://github.com/FFmpeg/FFmpeg/tree/n8.1

O supressor de ruído é o DeepFilterNet, de Hendrik Schröter, sob a licença MIT, que está em
`supressor-LICENSE.txt`: https://github.com/Rikorose/DeepFilterNet
