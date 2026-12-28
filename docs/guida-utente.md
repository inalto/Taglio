# Guida di Taglio

Taglio prepara disegni e immagini per macchine laser da taglio e incisione e controlla le macchine che capiscono il G-code.

**Nessuna funzione di Taglio è ancora stata provata su un laser vero.** Il controllo della macchina è stato provato solo con il simulatore interno. Usalo su una macchina solo restandole accanto, con l'arresto di emergenza a portata di mano, e comincia con una prova innocua a bassa potenza.

## Primi passi

- La finestra iniziale chiede il dispositivo. Scegli il simulatore per provare tutto senza macchina.
- Disegna con gli strumenti a sinistra, oppure importa un file con **File → Importa**.
- Ogni forma appartiene a una **lavorazione**, che ha un colore, una modalità, una velocità e una potenza. Fai clic su un colore in basso per assegnarlo alle forme selezionate.
- Premi **Anteprima** per vedere che cosa farà il laser.
- **Laser → Esporta G-code** scrive un file. **Avvia lavoro** invia il lavoro alla macchina collegata.

La modalità principiante nasconde le impostazioni poco usate. Attivarla o disattivarla in **Impostazioni → Generali** non fa perdere nulla.

## Disegno

- Tieni premuto Maiusc per aggiungere o togliere forme dalla selezione. Trascina verso destra per selezionare ciò che è tutto dentro, verso sinistra per ciò che viene toccato.
- La rotella del mouse ingrandisce, il tasto centrale sposta la vista.
- Lo strumento nodi sposta punti e maniglie. La riga di aiuto mostra i tasti per inserire, eliminare, spezzare, tagliare, prolungare e allineare i nodi.
- I campi numerici sotto il menu accettano calcoli e altre unità, per esempio `2in + 3`.
- **Ripristina sorgente modificabile** recupera testi e altre sorgenti convertite in tracciati.
- **Griglia** e **Serie circolare** restano modificabili. Trasformale in forme separate solo quando serve.

## Lavorazioni

- **Linea** segue il contorno. **Riempimento** incide l'interno a linee. **Riempimento a offset** segue la forma verso l'interno. **Immagine** incide le foto.
- Una lavorazione può avere più passaggi, per esempio prima il riempimento e poi la linea, ognuno con le proprie impostazioni.
- La **compensazione del taglio** sposta il taglio verso l'esterno nei contorni esterni e verso l'interno nei fori, così il pezzo mantiene la misura.
- I **ponticelli** tengono fermi i pezzi. Indica un numero, una distanza, oppure mettili con lo strumento apposito.
- L'ordine degli effetti è fisso: compensazione, punto di partenza e direzione, ponticelli, sovrataglio, entrata e uscita, passate.

## Testo e dati variabili

Il testo resta modificabile. Si può curvare, stringere a una larghezza o mettere su un tracciato. Taglio segnala i font e i caratteri mancanti.

Questi campi funzionano nei testi e nei codici:

- `{serial:04}`: numero di serie a quattro cifre
- `{date:%d/%m/%Y}` e `{date+30:%d/%m/%Y}`: data, anche spostata di alcuni giorni
- `{time:%H:%M}`: ora
- `{csv:Nome}`: colonna di un file CSV

Il pannello **Testo variabile** mostra i valori dei prossimi pezzi. Il contatore avanza solo quando un lavoro è davvero finito, non dopo un annullamento o un errore.

## Immagini

L'immagine originale non viene mai modificata. Luminosità, contrasto, gamma, nitidezza, retino, ritaglio e maschera si possono cambiare in ogni momento. **Vettorializza immagine** la trasforma in tracciati.

## Anteprima

Sposta il cursore o premi play. I colori mostrano la potenza o la lavorazione. Il tempo è una **stima** calcolata dalle velocità e dall'accelerazione del profilo. Non è una misura.

I problemi sono elencati accanto al disegno. Un lavoro con errori non si può avviare.

## Macchina

- **Collega** apre la connessione. Schede come Arduino si riavviano in quel momento.
- Esegui l'azzeramento prima di usare coordinate assolute.
- **Inquadra** percorre il contorno del lavoro a raggio spento.
- **Parti da** decide dove comincia il lavoro: nel suo posto assoluto, nella posizione attuale o nell'origine memorizzata.
- **Pausa** ferma il movimento e spegne il raggio. **Stop** chiude subito il lavoro. Lo stop del programma non sostituisce l'arresto di emergenza della macchina.
- Dopo un allarme, una connessione persa o un riavvio inatteso Taglio non riprende. Devi controllare la macchina e confermare la posizione.

Tutto ciò che riguarda il simulatore è marcato **SIMULATOR**.

## Telecamera, stampa e taglio

Il pannello della telecamera guida nella calibrazione dell'obiettivo e nell'allineamento con la macchina. Una calibrazione vale per una telecamera e una risoluzione; Taglio avvisa quando non corrispondono più.

Per **stampa e taglio**, stampa il disegno con due riferimenti. Porta il laser su ciascuno e memorizzalo. Il lavoro viene spostato e ruotato per combaciare con la stampa.

## Rotativo

Inserisci il diametro dell'oggetto. Usa **Un giro e ritorno** per controllare la scala: l'oggetto deve tornare nello stesso punto. Non azzerare la macchina mentre il rotativo è collegato al posto di un asse. L'immagine in basso mostra come il disegno si dispone sull'oggetto; trascinala per girarlo.

Per una testa che marca senza muovere l'oggetto, come una testa galvo che accetta G-code, collega il rotativo all'asse Z e scegli **Z**. Una striscia viene marcata sotto il centro della lente, poi l'oggetto gira. Il dispositivo deve avere un asse Z nelle impostazioni.

## Correzione del campo della lente

Le lenti delle teste galvo incurvano le linee rette. **Laser → Correggi il campo della lente…** apre un motivo di croci. Marcalo, misura dove si trovano le croci, inserisci le posizioni e calcola. La correzione vale poi per ogni lavoro di questo dispositivo. Prima del lavoro vero marca di nuovo il motivo e misuralo. Un portale mobile non richiede correzione.

## File sulla macchina

Le schede Marlin con scheda di memoria possono conservare un lavoro ed eseguirlo senza computer. Il pannello **File del controller** scrive, avvia ed elimina i file. Si può avviare solo un file scritto nella stessa sessione, perché Marlin non sa dire che cosa contiene un file. Un lavoro di questo tipo si può fermare ma non mettere in pausa. Se il collegamento cade, la macchina continua a lavorare: ricollegati e premi **Stop**, oppure usa l'arresto di emergenza.

## Altri programmi

Attiva **Impostazioni → Altri programmi → Accetta file da altri programmi**. La cartella `plugins` contiene un'estensione per Inkscape e una macro per CorelDRAW mai provata.

## Serie

Il pannello **Ripetizione** marca più pezzi e aspetta un clic tra uno e l'altro. Se il programma si chiude durante una serie, Taglio chiede che cosa è successo al pezzo in corso prima di continuare. Così nessun numero viene saltato o usato due volte a tua insaputa.

## I tuoi dati

- Taglio conserva copie di recupero, che trovi in **File → Copie di sicurezza e recupero**.
- Impostazioni, dispositivi, materiali e librerie si trasferiscono su un altro computer da **Impostazioni → Copie e scambio**.
- Una volta al giorno Taglio chiede a GitHub un piccolo file con il numero dell'ultima versione. Non invia nulla su di te
  o sul tuo lavoro. Puoi disattivarlo in Impostazioni > Aggiornamenti.

## Aggiornamenti

Quando c'è una nuova versione, accanto ai menu appare un pulsante. "Installa e riavvia" la scarica, ne controlla la firma,
chiede delle modifiche non salvate, la installa e riapre il progetto. Non installa nulla mentre una macchina è collegata o
un'altra finestra di Taglio è aperta.

Funziona per le copie installate con il programma di installazione di Windows, dall'immagine disco per Mac in una cartella
come Applicazioni, o con `install.sh` su Linux. Le copie solo estratte mostrano invece un collegamento alla pagina di
download. La versione 0.1.0 non sa aggiornarsi: installa la 0.2.0 a mano una volta.
- **Crea archivio di assistenza** mostra ogni parte dell'archivio prima di salvarlo. L'archivio non viene mai inviato.

## Che cosa non è supportato

Le centraline con protocolli non pubblicati, come Ruida, Trocen, TopWisdom e le schede galvo EZCAD o BSL, non funzionano. Sono elencate con il motivo. I progetti LightBurn, i file RD e altri formati proprietari non si possono aprire: esporta SVG o DXF dall'altro programma.

I controller di gioco non sono supportati su Linux.
