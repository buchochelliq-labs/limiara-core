//! What is particular to Portugal and not said by the sources.

/// Both sources, in a few words, beside every list.
pub const CREDIT: &str = "INE · DGT";
pub const LICENCE: &str = "CC BY 4.0";
/// How a postcode is written.
pub const POSTCODE: &str = "0000-000";

/// What the licence asks for: who made the data, the licence and where it
/// is, that it was changed and how, and that they do not answer for it. In
/// both languages of the app, one statement a line.
pub const NOTICE: &str = "\
Contém dados da Base Nacional de Moradas, © Instituto Nacional de Estatística, I.P. (INE), \
e da Carta Administrativa Oficial de Portugal 2025 (CAOP2025), © Direção-Geral do Território (DGT), \
disponibilizados sob a licença Creative Commons Atribuição 4.0 Internacional (CC BY 4.0): \
https://creativecommons.org/licenses/by/4.0/deed.pt
Os dados foram alterados: moradas associadas a freguesias, abreviaturas desenvolvidas, acentos \
repostos, grafias reunidas e registos omitidos. O INE e a DGT não aprovam nem garantem esta versão. \
Os dados são fornecidos sem garantias.
Contains data from the Base Nacional de Moradas, © Instituto Nacional de Estatística, I.P. (INE), \
and the Carta Administrativa Oficial de Portugal 2025 (CAOP2025), © Direção-Geral do Território \
(DGT), under the Creative Commons Attribution 4.0 International licence (CC BY 4.0): \
https://creativecommons.org/licenses/by/4.0/
The data was changed: addresses placed in parishes, abbreviations written out, accents restored, \
spellings joined and records left out. INE and DGT do not endorse or warrant this version. The \
data comes without warranties.
https://dados.gov.pt/pt/datasets/683983459fea4ec6fa457f07/";

/// Words of names as people type them, and how they are read. Small words
/// are passed over, and a title or a saint is found in short and in full.
pub const WORDS: [(&str, &str); 41] = [
    ("de", ""),
    ("da", ""),
    ("do", ""),
    ("das", ""),
    ("dos", ""),
    ("e", ""),
    // "1º", "1.º" and "1" are one: the second is folded to two words.
    ("o", ""),
    ("1o", "1"),
    ("primeiro", "1"),
    ("r", "rua"),
    ("av", "avenida"),
    ("tv", "travessa"),
    ("trav", "travessa"),
    ("pc", "praca"),
    ("pct", "praceta"),
    ("lg", "largo"),
    ("estr", "estrada"),
    ("qta", "quinta"),
    ("urb", "urbanizacao"),
    ("s", "sao"),
    ("santo", "sao"),
    ("santa", "sao"),
    ("sto", "sao"),
    ("sta", "sao"),
    ("dr", "doutor"),
    ("dra", "doutora"),
    ("eng", "engenheiro"),
    ("prof", "professor"),
    ("arq", "arquiteto"),
    ("arquitecto", "arquiteto"),
    ("d", "dom"),
    ("dona", "dom"),
    ("gen", "general"),
    ("cap", "capitao"),
    ("cel", "coronel"),
    ("ten", "tenente"),
    ("alm", "almirante"),
    ("mal", "marechal"),
    ("pe", "padre"),
    ("sr", "senhor"),
    ("sra", "senhora"),
];

/// Kinds of way as the address base shortens them. One it does not list, or
/// that may mean more than one thing, is left as it is written.
pub const TYPES: [(&str, &str); 48] = [
    ("R", "Rua"),
    ("AV", "Avenida"),
    ("TV", "Travessa"),
    ("PCT", "Praceta"),
    ("PC", "Praça"),
    ("LG", "Largo"),
    ("ESTR", "Estrada"),
    ("BC", "Beco"),
    ("CAM", "Caminho"),
    ("CC", "Calçada"),
    ("AL", "Alameda"),
    ("URB", "Urbanização"),
    ("BR", "Bairro"),
    ("QTA", "Quinta"),
    ("MTE", "Monte"),
    ("SIT", "Sítio"),
    ("CSL", "Casal"),
    ("VR", "Vereda"),
    ("LOTEAM", "Loteamento"),
    ("HRD", "Herdade"),
    ("AZ", "Azinhaga"),
    ("PTO", "Pátio"),
    ("IMP", "Impasse"),
    ("QLHA", "Quelha"),
    ("LAD", "Ladeira"),
    ("ZN", "Zona"),
    ("ESCNH", "Escadinhas"),
    ("RAMP", "Rampa"),
    ("ESC", "Escadas"),
    ("CM", "Caminho Municipal"),
    ("EM", "Estrada Municipal"),
    ("EN", "Estrada Nacional"),
    ("ER", "Estrada Regional"),
    ("CPO", "Campo"),
    ("FTE", "Fonte"),
    ("ALDT", "Aldeamento"),
    ("PTE", "Ponte"),
    ("PQ", "Parque"),
    ("ROT", "Rotunda"),
    ("TERR", "Terreiro"),
    ("VAR", "Variante"),
    ("JRD", "Jardim"),
    ("RAM", "Ramal"),
    ("RLA", "Ruela"),
    ("LEV", "Levada"),
    ("VLA", "Viela"),
    ("VL", "Vila"),
    ("CAN", "Canada"),
];

/// Other first words that make a name one of a way or a place and not of a
/// house, written in full.
pub const FULL_TYPES: [&str; 32] = [
    "Lugar",
    "Ilha",
    "Volta",
    "Passeio",
    "Via",
    "Canto",
    "Cais",
    "Rossio",
    "Aceiro",
    "Alto",
    "Vale",
    "Horta",
    "Cerro",
    "Foros",
    "Aldeia",
    "Tapada",
    "Courela",
    "Outeiro",
    "Casais",
    "Cerca",
    "Encosta",
    "Carreira",
    "Portela",
    "Circular",
    "Recta",
    "Praia",
    "Adro",
    "Esplanada",
    "Recanto",
    "Carreiro",
    "Calçadinha",
    "Quintinha",
];

/// Farms and hamlets: one with a person's name and hardly an address is
/// somebody's home.
pub const FARMS: [&str; 19] = [
    "Quinta",
    "Monte",
    "Casal",
    "Herdade",
    "Sítio",
    "Lugar",
    "Viela",
    "Pátio",
    "Vila",
    "Horta",
    "Vale",
    "Foros",
    "Courela",
    "Tapada",
    "Cerro",
    "Alto",
    "Outeiro",
    "Casais",
    "Quintinha",
];

/// Words inside names with one meaning. Titles keep their usual short form.
pub const SHORT_WORDS: [(&str, &str); 28] = [
    ("QTA", "Quinta"),
    ("STO", "Santo"),
    ("STA", "Santa"),
    ("NSA", "Nossa"),
    ("SRA", "Senhora"),
    ("SR", "Senhor"),
    ("MTE", "Monte"),
    ("BR", "Bairro"),
    ("URB", "Urbanização"),
    ("GEN", "General"),
    ("CAP", "Capitão"),
    ("COMEND", "Comendador"),
    ("CMDT", "Comandante"),
    ("FR", "Frei"),
    ("ALM", "Almirante"),
    ("MAL", "Marechal"),
    ("CONS", "Conselheiro"),
    ("TEN", "Tenente"),
    ("CSL", "Casal"),
    ("CEL", "Coronel"),
    ("CONEGO", "Cónego"),
    ("DR", "Dr."),
    ("DRA", "Dra."),
    ("ENG", "Eng."),
    ("PROF", "Prof."),
    ("ARQ", "Arq."),
    ("DR.", "Dr."),
    ("ENG.", "Eng."),
];

/// Titles shown in the source's own short form, with a full stop.
pub const TITLES: [&str; 13] = [
    "VISC", "EMB", "COR", "MQ", "DQ", "PRES", "SARG", "COND", "MAJ", "ALF", "BRIG", "SEN", "PRF",
];

/// Short forms with more than one meaning: shown as they are.
pub const UNCLEAR: [&str; 41] = [
    "PE", "INF", "FTE", "CX", "CXP", "CCI", "LT", "ENT", "EDF", "BL", "CTR", "CTE", "VER", "ESC",
    "AP", "ALDT", "PTO", "AZ", "LG", "AV", "TV", "PC", "PCT", "R", "EN", "EM", "CM", "ER", "CC",
    "BC", "CAM", "ESTR", "AL", "SIT", "N", "SN", "CP", "ZN", "VV", "VL", "IC",
];

/// "S" before one of these is "São", "Santa" or "Santo".
pub const SAO: &str = "PEDRO JOAO JOSE MIGUEL SEBASTIAO MARTINHO TIAGO BENTO ROQUE PAULO LOURENCO \
BARTOLOMEU FRANCISCO JORGE MAMEDE DOMINGOS VICENTE SALVADOR BRAS CRISTOVAO JULIAO BERNARDO GONCALO \
TOME LUIS ROMAO NICOLAU MATEUS GABRIEL RAFAEL SIMAO PAIO LAZARO MARCOS LUCAS JERONIMO BERNARDINO \
TORCATO GENS JOAQUIM TEOTONIO VITOR FELIX LEONARDO CAETANO MACARIO DINIS FRUTUOSO MARCAL GREGORIO \
CARLOS PANTALEAO GERALDO ESTEVAO FELIPE FILIPE GIAO COSME GIL ROSENDO SILVESTRE CLEMENTE CIPRIANO \
BRISSOS BENEDITO MARINHO TOMAS PELAGIO FACUNDO BOAVENTURA BRUNO CONSTANTINO";
pub const SANTA: &str =
    "MARIA ISABEL QUITERIA BARBARA LUZIA CATARINA MARTA RITA EULALIA CLARA CRUZ \
TERESA MARINHA IRIA LEOCADIA MARGARIDA EUFEMIA COMBA JUSTA APOLONIA MADALENA CECILIA SUSANA \
ENGRACIA LUCIA MONICA";
pub const SANTO: &str = "ANTONIO AMARO ILDEFONSO ANDRE INACIO AMBROSIO ANTAO ADRIAO ALEIXO ELOI \
OVIDIO AGOSTINHO ISIDORO ISIDRO EMILIAO";

/// "D" before one of these is "d'": Olho d'Água.
pub const ELIDED: &str = "AGUA ALEM AVO OURO ARCOS EL ARGA ARCA AIRE EGUA EGUAS ALTE ORNELAS";

/// What a house, a lot or a letterbox is called by. After a street's name,
/// the rest is not the street's.
pub const HOUSE_WORDS: &str =
    "CASA VIVENDA MORADIA FAMILIA LT LOTE ENT ENTRADA BLOCO CCI CX CXP EDF \
EDIFICIO SN APARTADO ANEXO BL PORTA VIV";

/// Words with a meaning both with an accent and without. The source says
/// which in some of its records and not in others, so they stay as written.
pub const EITHER: &str =
    "MARCO PAIS PE SE AVO A E O AS OS NA NO CHA EIRO MOURA ROMA MACA IRMA ESTA \
CORTE LOUCA ROCA FACA CAPELA QUINTA QUINTAS MARQUES REGO BARREIRO PINHEIRO SALGUEIRO TEM ATE SO DA \
MAO PELO PARA PORTO DE FORA COCO SABIA SECRETARIA SILVA TELES MOES SOL PEREIRO VENDA CAGADA BOTICA \
SAIBRO CARVALHO AMEIXOEIRA MANHA CARA ROLAO BOLA PAPA ORFA ALEXANDRE MARIOLA VITORIANO PAOLO RAUL";

/// First names common in the names of streets, beside those the source
/// itself puts after a title.
pub const FIRST_NAMES: &str =
    "JOSE JOAO MARIA VASCO CAMILO ECA ALMEIDA EGAS FERNAO GAGO BERNARDIM \
GIL AMALIA FLORBELA SOPHIA MARQUES AQUILINO TEOFILO RAMALHO ANTERO ARISTIDES SA SERPA ALEXANDRE \
ZECA PERO DAMIAO NUNO BARTOLOMEU DIOGO AFONSO MOUZINHO BOCAGE GARCIA RAINHA REI INFANTE CANDIDO \
ABEL ABILIO ADAO ADELAIDE ADELINO ADELINA ADRIANO ADRIANA AGOSTINHO AIRES ALBANO ALBERTO ALBERTINA \
ALBINO ALCINO ALDA ALFREDO ALICE ALVARO AMADEU AMANDIO AMELIA AMERICO ANA ANABELA ANACLETO ANDRE \
ANDREIA ANGELA ANGELO ANIBAL ANTONIO ANTONIA ARLINDO ARMANDO ARMINDO ARNALDO ARTUR AUGUSTO AUGUSTA \
AURELIO AURORA AVELINO BEATRIZ BELMIRO BENJAMIM BENTO BERNARDO BERNARDINO BRITES BRUNO CARLA CARLOS \
CARLOTA CARMINDA CAROLINA CASIMIRO CATARINA CECILIA CELESTE CELESTINO CESAR CIPRIANO CLARA CLAUDIO \
CLAUDIA CLEMENTE CONCEICAO CONSTANTINO CRISTIANO CRISTINA CRISTOVAO CUSTODIO DANIEL DAVID DELFIM \
DEOLINDA DINA DINIS DIOGA DOMINGOS DOMINGAS DUARTE EDMUNDO EDUARDO ELIAS ELISA ELVIRA EMILIA EMILIO \
ERMELINDA ERNESTO ESTEVAO ETELVINA EUGENIO EUGENIA EURICO EVA EVARISTO FAUSTINO FAUSTO FELICIANO \
FELISBERTO FERNANDA FERNANDO FILIPE FILIPA FILOMENA FIRMINO FLORINDA FRANCISCO FRANCISCA FREDERICO \
GABRIEL GASPAR GERMANO GERTRUDES GLORIA GONCALO GRACINDA GREGORIO GUILHERME GUILHERMINA GUSTAVO \
HELENA HELDER HENRIQUE HERCULANO HERMINIA HERMINIO HILARIO HORACIO HUGO IDALINA IGNACIO INACIO INES \
IRENE ISAAC ISABEL ISAURA ISIDORO IVO JACINTO JACINTA JACOB JAIME JANUARIO JERONIMO JOANA JOAQUIM \
JOAQUINA JOEL JORGE JOSEFA JUDITE JULIA JULIANA JULIAO JULIO JUSTINO LAURA LAURINDA LAURINDO LEANDRO \
LEONARDO LEONEL LEONOR LEOPOLDO LIDIA LINO LOURENCO LOURDES LUCAS LUCIA LUCIANO LUCILIA LUCINDA LUDOVINA \
LUIS LUISA LUIZ MADALENA MAFALDA MANUEL MANUELA MARCELINO MARCELO MARCOS MARGARIDA MARIANA MARIANO \
MARINA MARIO MARTA MARTIM MARTINHO MATEUS MATIAS MATILDE MAURICIO MAXIMINO MERCEDES MIGUEL MOISES \
MONICA NARCISO NATALIA NATERCIA NELSON NICOLAU NOEMIA NORBERTO OCTAVIO OLGA OLINDA OLIVIA ORLANDO \
OSCAR OSVALDO OTAVIO PALMIRA PATRICIA PAULA PAULINO PAULO PEDRO PIEDADE POLICARPO PRAZERES QUINTINO \
QUITERIA RAFAEL RAIMUNDO RAMIRO RAQUEL RAUL RICARDO RITA ROBERTO RODRIGO ROGERIO ROMAO ROQUE ROSA \
ROSALINA ROSARIA RUBEN RUI SABINO SALOME SALVADOR SAMUEL SANDRA SARA SEBASTIAO SERAFIM SERGIO SEVERINO \
SILVERIO SILVESTRE SILVIA SILVINO SIMAO SOFIA SUSANA TERESA TERTULIANO TIAGO TIBURCIO TOMAS TOMASIA \
TOME URBANO VALENTIM VALDEMAR VALERIO VENANCIO VERISSIMO VICENTE VICTOR VIOLANTE VIRGILIO VIRGINIA \
VIRIATO VITALINO VITOR VITORIA VITORINO XAVIER ZACARIAS ZEFERINO ZE ZULMIRA";
/// Titles that a person's name follows.
pub const BEFORE_NAMES: &str = "DR DRA PROF ENG CAP GEN ARQ TEN PE COMEND SR";

/// What people are called by before their name or instead of it, in the
/// short form where there is one.
pub const PEOPLE: &str = "DR DRA DOUTORA PROF PROFESSORA ENG ENGENHEIRA CAP GEN ARQ ARQUITETA \
ARQUITECTA TEN PE COMEND SR SRA SENHORES DOM DONA CEL CORONEL MAJ MAJOR SARG SARGENTO CMDT ALM MAL \
BRIG CONS FR FREI CONEGO MESTRE MESTRA TI TIO TIA TIOS TIAS VIUVA VVA IRMAOS IRMAS MENINO MENINA \
MENINOS MENINAS COMPADRE COMADRE AVO";
/// Before a name, these make it a saint's or Our Lady.
pub const HOLY: &str = "S SAO SANTO SANTA STO STA NOSSA NSA N";

/// What a unit or a floor is called, beside numbers and one letter.
pub const DOORS: &str =
    "DTO DTA DT DIR DIREITO DIREITA ESQ ESQUERDO ESQUERDA FTE FT FRT FRENTE TRAS \
TRZ TRASEIRAS POSTERIOR CTO CENTRO CENTRAL RC CV CAVE SCV SUBCAVE LJ LOJA LJA AP APT APARTAMENTO \
APTO FR FRACAO FRACCAO AND ANDAR PISO BL BLOCO SOTAO GAR GARAGEM ARM HAB SL SALA ESC ENT LT LOTE \
NASCENTE POENTE NORTE SUL";

/// Small words, which a name keeps when the source has them.
pub const SMALL: &str = "DE DA DO DOS DAS E A O AS OS AO À EM NO NA COM PARA D";
/// The ones the source leaves out as often as not.
pub const PARTICLES: &str = "DE DA DO DOS DAS E";

/// Endings of three letters that are words and not the short form of a
/// municipality that the source writes after some localities.
pub const NOT_CODES: &str = "RIO VER SUL MAR REI PAZ BOA COA MOU";
/// How the official name of a merged parish starts.
pub const MERGED: &str = "União d";
