#[path = "common/shipping.rs"]
mod shipping;

#[path = "common/reads.rs"]
mod reads;

use std::collections::BTreeMap;
use std::path::PathBuf;

const BRITISH: &[(&str, &str)] = &[
    ("abridgement", "abridgment"),
    ("acknowledgement", "acknowledgment"),
    ("acknowledgements", "acknowledgments"),
    ("aeroplane", "airplane"),
    ("ageing", "aging"),
    ("aluminium", "aluminum"),
    ("amongst", "among"),
    ("analogue", "analog"),
    ("analogues", "analogs"),
    ("analyse", "analyze"),
    ("analysed", "analyzed"),
    ("analysing", "analyzing"),
    ("apologise", "apologize"),
    ("apologised", "apologized"),
    ("apologises", "apologizes"),
    ("apologising", "apologizing"),
    ("appal", "appall"),
    ("appals", "appalls"),
    ("appetiser", "appetizer"),
    ("armour", "armor"),
    ("armoured", "armored"),
    ("armouring", "armoring"),
    ("armours", "armors"),
    ("armoury", "armory"),
    ("artefact", "artifact"),
    ("artefacts", "artifacts"),
    ("authorisation", "authorization"),
    ("authorisations", "authorizations"),
    ("authorise", "authorize"),
    ("authorised", "authorized"),
    ("authoriser", "authorizer"),
    ("authorisers", "authorizers"),
    ("authorises", "authorizes"),
    ("authorising", "authorizing"),
    ("behaviour", "behavior"),
    ("behavioural", "behavioral"),
    ("behaviours", "behaviors"),
    ("calibre", "caliber"),
    ("cancelled", "canceled"),
    ("canceller", "canceler"),
    ("cancellers", "cancelers"),
    ("cancelling", "canceling"),
    ("candour", "candor"),
    ("candours", "candors"),
    ("capitalisation", "capitalization"),
    ("capitalisations", "capitalizations"),
    ("capitalise", "capitalize"),
    ("capitalised", "capitalized"),
    ("capitalises", "capitalizes"),
    ("capitalising", "capitalizing"),
    ("catalogue", "catalog"),
    ("catalogued", "cataloged"),
    ("catalogues", "catalogs"),
    ("catalyse", "catalyze"),
    ("categorisation", "categorization"),
    ("categorisations", "categorizations"),
    ("categorise", "categorize"),
    ("categorised", "categorized"),
    ("categorises", "categorizes"),
    ("categorising", "categorizing"),
    ("centralisation", "centralization"),
    ("centralisations", "centralizations"),
    ("centralise", "centralize"),
    ("centralised", "centralized"),
    ("centralises", "centralizes"),
    ("centralising", "centralizing"),
    ("centre", "center"),
    ("centred", "centered"),
    ("centres", "centers"),
    ("centring", "centering"),
    ("channelled", "channeled"),
    ("channeller", "channeler"),
    ("channellers", "channelers"),
    ("channelling", "channeling"),
    ("characterisation", "characterization"),
    ("characterisations", "characterizations"),
    ("characterise", "characterize"),
    ("characterised", "characterized"),
    ("characterises", "characterizes"),
    ("characterising", "characterizing"),
    ("cheque", "check"),
    ("cheques", "checks"),
    ("civilisation", "civilization"),
    ("civilisations", "civilizations"),
    ("civilise", "civilize"),
    ("civilised", "civilized"),
    ("civilises", "civilizes"),
    ("civilising", "civilizing"),
    ("clamour", "clamor"),
    ("clamoured", "clamored"),
    ("clamouring", "clamoring"),
    ("clamours", "clamors"),
    ("colonisation", "colonization"),
    ("colonisations", "colonizations"),
    ("colonise", "colonize"),
    ("colonised", "colonized"),
    ("colonises", "colonizes"),
    ("colonising", "colonizing"),
    ("colour", "color"),
    ("coloured", "colored"),
    ("colourful", "colorful"),
    ("colouring", "coloring"),
    ("colours", "colors"),
    ("connexion", "connection"),
    ("cosier", "cozier"),
    ("counselled", "counseled"),
    ("counseller", "counseler"),
    ("counsellers", "counselers"),
    ("counselling", "counseling"),
    ("counsellor", "counselor"),
    ("counsellors", "counselors"),
    ("criticise", "criticize"),
    ("criticised", "criticized"),
    ("criticises", "criticizes"),
    ("criticising", "criticizing"),
    ("crystallise", "crystallize"),
    ("crystallised", "crystallized"),
    ("crystallises", "crystallizes"),
    ("crystallising", "crystallizing"),
    ("customisation", "customization"),
    ("customisations", "customizations"),
    ("customise", "customize"),
    ("customised", "customized"),
    ("customiser", "customizer"),
    ("customisers", "customizers"),
    ("customises", "customizes"),
    ("customising", "customizing"),
    ("decentralisation", "decentralization"),
    ("decentralisations", "decentralizations"),
    ("decentralise", "decentralize"),
    ("decentralised", "decentralized"),
    ("decentralises", "decentralizes"),
    ("decentralising", "decentralizing"),
    ("defence", "defense"),
    ("defences", "defenses"),
    ("demeanour", "demeanor"),
    ("demeanours", "demeanors"),
    ("demoralise", "demoralize"),
    ("demoralised", "demoralized"),
    ("demoralises", "demoralizes"),
    ("demoralising", "demoralizing"),
    ("dependant", "dependent"),
    ("deserialisation", "deserialization"),
    ("deserialisations", "deserializations"),
    ("deserialise", "deserialize"),
    ("deserialised", "deserialized"),
    ("deserialises", "deserializes"),
    ("deserialising", "deserializing"),
    ("despatch", "dispatch"),
    ("desynchronise", "desynchronize"),
    ("desynchronised", "desynchronized"),
    ("desynchronises", "desynchronizes"),
    ("desynchronising", "desynchronizing"),
    ("dialled", "dialed"),
    ("dialler", "dialer"),
    ("diallers", "dialers"),
    ("dialling", "dialing"),
    ("distil", "distill"),
    ("distils", "distills"),
    ("dramatisation", "dramatization"),
    ("dramatisations", "dramatizations"),
    ("dramatise", "dramatize"),
    ("dramatised", "dramatized"),
    ("dramatises", "dramatizes"),
    ("dramatising", "dramatizing"),
    ("draught", "draft"),
    ("draughts", "drafts"),
    ("dreamt", "dreamed"),
    ("economise", "economize"),
    ("economised", "economized"),
    ("economises", "economizes"),
    ("economising", "economizing"),
    ("emphasise", "emphasize"),
    ("emphasised", "emphasized"),
    ("emphasises", "emphasizes"),
    ("emphasising", "emphasizing"),
    ("encyclopaedia", "encyclopedia"),
    ("endeavour", "endeavor"),
    ("endeavoured", "endeavored"),
    ("endeavouring", "endeavoring"),
    ("endeavours", "endeavors"),
    ("energise", "energize"),
    ("energised", "energized"),
    ("energises", "energizes"),
    ("energising", "energizing"),
    ("enquire", "inquire"),
    ("enquiries", "inquiries"),
    ("enquiry", "inquiry"),
    ("enrol", "enroll"),
    ("enrolment", "enrollment"),
    ("enrols", "enrolls"),
    ("enthral", "enthrall"),
    ("equalisation", "equalization"),
    ("equalisations", "equalizations"),
    ("equalise", "equalize"),
    ("equalised", "equalized"),
    ("equalises", "equalizes"),
    ("equalising", "equalizing"),
    ("familiarisation", "familiarization"),
    ("familiarisations", "familiarizations"),
    ("familiarise", "familiarize"),
    ("familiarised", "familiarized"),
    ("familiarises", "familiarizes"),
    ("familiarising", "familiarizing"),
    ("fantasise", "fantasize"),
    ("fantasised", "fantasized"),
    ("fantasises", "fantasizes"),
    ("fantasising", "fantasizing"),
    ("favour", "favor"),
    ("favourable", "favorable"),
    ("favoured", "favored"),
    ("favouring", "favoring"),
    ("favourite", "favorite"),
    ("favourites", "favorites"),
    ("favours", "favors"),
    ("fertilisation", "fertilization"),
    ("fertilisations", "fertilizations"),
    ("fertilise", "fertilize"),
    ("fertilised", "fertilized"),
    ("fertilises", "fertilizes"),
    ("fertilising", "fertilizing"),
    ("fervour", "fervor"),
    ("fervours", "fervors"),
    ("fibre", "fiber"),
    ("fibres", "fibers"),
    ("finalisation", "finalization"),
    ("finalisations", "finalizations"),
    ("finalise", "finalize"),
    ("finalised", "finalized"),
    ("finalises", "finalizes"),
    ("finalising", "finalizing"),
    ("flavour", "flavor"),
    ("flavoured", "flavored"),
    ("flavouring", "flavoring"),
    ("flavours", "flavors"),
    ("formalisation", "formalization"),
    ("formalisations", "formalizations"),
    ("formalise", "formalize"),
    ("formalised", "formalized"),
    ("formalises", "formalizes"),
    ("formalising", "formalizing"),
    ("fraternise", "fraternize"),
    ("fraternised", "fraternized"),
    ("fraternises", "fraternizes"),
    ("fraternising", "fraternizing"),
    ("fuelled", "fueled"),
    ("fueller", "fueler"),
    ("fuellers", "fuelers"),
    ("fuelling", "fueling"),
    ("fulfil", "fulfill"),
    ("fulfilment", "fulfillment"),
    ("fulfils", "fulfills"),
    ("gaol", "jail"),
    ("generalisation", "generalization"),
    ("generalisations", "generalizations"),
    ("generalise", "generalize"),
    ("generalised", "generalized"),
    ("generalises", "generalizes"),
    ("generalising", "generalizing"),
    ("globalisation", "globalization"),
    ("globalisations", "globalizations"),
    ("globalise", "globalize"),
    ("globalised", "globalized"),
    ("globalises", "globalizes"),
    ("globalising", "globalizing"),
    ("gramme", "gram"),
    ("grey", "gray"),
    ("greyed", "grayed"),
    ("greying", "graying"),
    ("greyscale", "grayscale"),
    ("harbour", "harbor"),
    ("harboured", "harbored"),
    ("harbouring", "harboring"),
    ("harbours", "harbors"),
    ("harmonisation", "harmonization"),
    ("harmonisations", "harmonizations"),
    ("harmonise", "harmonize"),
    ("harmonised", "harmonized"),
    ("harmonises", "harmonizes"),
    ("harmonising", "harmonizing"),
    ("honour", "honor"),
    ("honourable", "honorable"),
    ("honoured", "honored"),
    ("honouring", "honoring"),
    ("honours", "honors"),
    ("hospitalisation", "hospitalization"),
    ("hospitalisations", "hospitalizations"),
    ("hospitalise", "hospitalize"),
    ("hospitalised", "hospitalized"),
    ("hospitalises", "hospitalizes"),
    ("hospitalising", "hospitalizing"),
    ("humanisation", "humanization"),
    ("humanisations", "humanizations"),
    ("humanise", "humanize"),
    ("humanised", "humanized"),
    ("humanises", "humanizes"),
    ("humanising", "humanizing"),
    ("humour", "humor"),
    ("humoured", "humored"),
    ("humouring", "humoring"),
    ("humourous", "humorous"),
    ("humours", "humors"),
    ("hypnotise", "hypnotize"),
    ("hypnotised", "hypnotized"),
    ("hypnotises", "hypnotizes"),
    ("hypnotising", "hypnotizing"),
    ("idealisation", "idealization"),
    ("idealisations", "idealizations"),
    ("idealise", "idealize"),
    ("idealised", "idealized"),
    ("idealises", "idealizes"),
    ("idealising", "idealizing"),
    ("idolise", "idolize"),
    ("idolised", "idolized"),
    ("idolises", "idolizes"),
    ("idolising", "idolizing"),
    ("immunisation", "immunization"),
    ("immunisations", "immunizations"),
    ("immunise", "immunize"),
    ("immunised", "immunized"),
    ("immunises", "immunizes"),
    ("immunising", "immunizing"),
    ("industrialisation", "industrialization"),
    ("industrialisations", "industrializations"),
    ("industrialise", "industrialize"),
    ("industrialised", "industrialized"),
    ("industrialises", "industrializes"),
    ("industrialising", "industrializing"),
    ("initialisation", "initialization"),
    ("initialisations", "initializations"),
    ("initialise", "initialize"),
    ("initialised", "initialized"),
    ("initialiser", "initializer"),
    ("initialisers", "initializers"),
    ("initialises", "initializes"),
    ("initialising", "initializing"),
    ("instalment", "installment"),
    ("instalments", "installments"),
    ("instil", "instill"),
    ("instils", "instills"),
    ("itemisation", "itemization"),
    ("itemisations", "itemizations"),
    ("itemise", "itemize"),
    ("itemised", "itemized"),
    ("itemises", "itemizes"),
    ("itemising", "itemizing"),
    ("jeopardise", "jeopardize"),
    ("jeopardised", "jeopardized"),
    ("jeopardises", "jeopardizes"),
    ("jeopardising", "jeopardizing"),
    ("jeweller", "jeweler"),
    ("jewellery", "jewelry"),
    ("judgement", "judgment"),
    ("judgements", "judgments"),
    ("kerb", "curb"),
    ("kilogramme", "kilogram"),
    ("labelled", "labeled"),
    ("labeller", "labeler"),
    ("labellers", "labelers"),
    ("labelling", "labeling"),
    ("labour", "labor"),
    ("laboured", "labored"),
    ("labourer", "laborer"),
    ("labouring", "laboring"),
    ("labours", "labors"),
    ("learnt", "learned"),
    ("legalisation", "legalization"),
    ("legalisations", "legalizations"),
    ("legalise", "legalize"),
    ("legalised", "legalized"),
    ("legalises", "legalizes"),
    ("legalising", "legalizing"),
    ("levelled", "leveled"),
    ("leveller", "leveler"),
    ("levellers", "levelers"),
    ("levelling", "leveling"),
    ("liberalisation", "liberalization"),
    ("liberalisations", "liberalizations"),
    ("liberalise", "liberalize"),
    ("liberalised", "liberalized"),
    ("liberalises", "liberalizes"),
    ("liberalising", "liberalizing"),
    ("licence", "license"),
    ("licenced", "licensed"),
    ("licences", "licenses"),
    ("litre", "liter"),
    ("litres", "liters"),
    ("localisation", "localization"),
    ("localisations", "localizations"),
    ("localise", "localize"),
    ("localised", "localized"),
    ("localises", "localizes"),
    ("localising", "localizing"),
    ("lodgement", "lodgment"),
    ("lustre", "luster"),
    ("magnetisation", "magnetization"),
    ("magnetisations", "magnetizations"),
    ("magnetise", "magnetize"),
    ("magnetised", "magnetized"),
    ("magnetises", "magnetizes"),
    ("magnetising", "magnetizing"),
    ("manoeuvre", "maneuver"),
    ("marginalisation", "marginalization"),
    ("marginalisations", "marginalizations"),
    ("marginalise", "marginalize"),
    ("marginalised", "marginalized"),
    ("marginalises", "marginalizes"),
    ("marginalising", "marginalizing"),
    ("marvelled", "marveled"),
    ("marveller", "marveler"),
    ("marvellers", "marvelers"),
    ("marvelling", "marveling"),
    ("marvellous", "marvelous"),
    ("materialisation", "materialization"),
    ("materialisations", "materializations"),
    ("materialise", "materialize"),
    ("materialised", "materialized"),
    ("materialises", "materializes"),
    ("materialising", "materializing"),
    ("maximisation", "maximization"),
    ("maximisations", "maximizations"),
    ("maximise", "maximize"),
    ("maximised", "maximized"),
    ("maximises", "maximizes"),
    ("maximising", "maximizing"),
    ("mechanisation", "mechanization"),
    ("mechanisations", "mechanizations"),
    ("mechanise", "mechanize"),
    ("mechanised", "mechanized"),
    ("mechanises", "mechanizes"),
    ("mechanising", "mechanizing"),
    ("mediaeval", "medieval"),
    ("memorisation", "memorization"),
    ("memorisations", "memorizations"),
    ("memorise", "memorize"),
    ("memorised", "memorized"),
    ("memoriser", "memorizer"),
    ("memorisers", "memorizers"),
    ("memorises", "memorizes"),
    ("memorising", "memorizing"),
    ("mesmerise", "mesmerize"),
    ("mesmerised", "mesmerized"),
    ("mesmerises", "mesmerizes"),
    ("mesmerising", "mesmerizing"),
    ("metre", "meter"),
    ("metres", "meters"),
    ("militarisation", "militarization"),
    ("militarisations", "militarizations"),
    ("militarise", "militarize"),
    ("militarised", "militarized"),
    ("militarises", "militarizes"),
    ("militarising", "militarizing"),
    ("minimisation", "minimization"),
    ("minimisations", "minimizations"),
    ("minimise", "minimize"),
    ("minimised", "minimized"),
    ("minimises", "minimizes"),
    ("minimising", "minimizing"),
    ("mislabelled", "mislabeled"),
    ("mobilisation", "mobilization"),
    ("mobilisations", "mobilizations"),
    ("mobilise", "mobilize"),
    ("mobilised", "mobilized"),
    ("mobilises", "mobilizes"),
    ("mobilising", "mobilizing"),
    ("modelled", "modeled"),
    ("modeller", "modeler"),
    ("modellers", "modelers"),
    ("modelling", "modeling"),
    ("modernisation", "modernization"),
    ("modernisations", "modernizations"),
    ("modernise", "modernize"),
    ("modernised", "modernized"),
    ("modernises", "modernizes"),
    ("modernising", "modernizing"),
    ("moralise", "moralize"),
    ("moralised", "moralized"),
    ("moralises", "moralizes"),
    ("moralising", "moralizing"),
    ("mould", "mold"),
    ("moulded", "molded"),
    ("moulds", "molds"),
    ("moustache", "mustache"),
    ("nationalisation", "nationalization"),
    ("nationalisations", "nationalizations"),
    ("nationalise", "nationalize"),
    ("nationalised", "nationalized"),
    ("nationalises", "nationalizes"),
    ("nationalising", "nationalizing"),
    ("naturalisation", "naturalization"),
    ("naturalisations", "naturalizations"),
    ("naturalise", "naturalize"),
    ("naturalised", "naturalized"),
    ("naturalises", "naturalizes"),
    ("naturalising", "naturalizing"),
    ("neighbour", "neighbor"),
    ("neighboured", "neighbored"),
    ("neighbourhood", "neighborhood"),
    ("neighbourhoods", "neighborhoods"),
    ("neighbouring", "neighboring"),
    ("neighbours", "neighbors"),
    ("neutralisation", "neutralization"),
    ("neutralisations", "neutralizations"),
    ("neutralise", "neutralize"),
    ("neutralised", "neutralized"),
    ("neutralises", "neutralizes"),
    ("neutralising", "neutralizing"),
    ("normalisation", "normalization"),
    ("normalisations", "normalizations"),
    ("normalise", "normalize"),
    ("normalised", "normalized"),
    ("normaliser", "normalizer"),
    ("normalisers", "normalizers"),
    ("normalises", "normalizes"),
    ("normalising", "normalizing"),
    ("notarisation", "notarization"),
    ("notarisations", "notarizations"),
    ("notarise", "notarize"),
    ("notarised", "notarized"),
    ("notarises", "notarizes"),
    ("notarising", "notarizing"),
    ("odour", "odor"),
    ("odours", "odors"),
    ("offence", "offense"),
    ("offences", "offenses"),
    ("optimiser", "optimizer"),
    ("optimisers", "optimizers"),
    ("organisation", "organization"),
    ("organisations", "organizations"),
    ("organise", "organize"),
    ("organised", "organized"),
    ("organiser", "organizer"),
    ("organisers", "organizers"),
    ("organises", "organizes"),
    ("organising", "organizing"),
    ("orientated", "oriented"),
    ("ostracise", "ostracize"),
    ("ostracised", "ostracized"),
    ("ostracises", "ostracizes"),
    ("ostracising", "ostracizing"),
    ("oxidise", "oxidize"),
    ("oxidised", "oxidized"),
    ("oxidises", "oxidizes"),
    ("oxidising", "oxidizing"),
    ("panelled", "paneled"),
    ("paneller", "paneler"),
    ("panellers", "panelers"),
    ("panelling", "paneling"),
    ("paralyse", "paralyze"),
    ("paralysed", "paralyzed"),
    ("parameterisation", "parameterization"),
    ("parameterisations", "parameterizations"),
    ("parameterise", "parameterize"),
    ("parameterised", "parameterized"),
    ("parameterises", "parameterizes"),
    ("parameterising", "parameterizing"),
    ("parlour", "parlor"),
    ("parlours", "parlors"),
    ("patronise", "patronize"),
    ("patronised", "patronized"),
    ("patronises", "patronizes"),
    ("patronising", "patronizing"),
    ("penalise", "penalize"),
    ("penalised", "penalized"),
    ("penalises", "penalizes"),
    ("penalising", "penalizing"),
    ("personalisation", "personalization"),
    ("personalisations", "personalizations"),
    ("personalise", "personalize"),
    ("personalised", "personalized"),
    ("personalises", "personalizes"),
    ("personalising", "personalizing"),
    ("plagiarise", "plagiarize"),
    ("plagiarised", "plagiarized"),
    ("plagiarises", "plagiarizes"),
    ("plagiarising", "plagiarizing"),
    ("plough", "plow"),
    ("polarisation", "polarization"),
    ("polarisations", "polarizations"),
    ("polarise", "polarize"),
    ("polarised", "polarized"),
    ("polarises", "polarizes"),
    ("polarising", "polarizing"),
    ("popularisation", "popularization"),
    ("popularisations", "popularizations"),
    ("popularise", "popularize"),
    ("popularised", "popularized"),
    ("popularises", "popularizes"),
    ("popularising", "popularizing"),
    ("practise", "practice"),
    ("practised", "practiced"),
    ("practising", "practicing"),
    ("pretence", "pretense"),
    ("prioritisation", "prioritization"),
    ("prioritisations", "prioritizations"),
    ("prioritise", "prioritize"),
    ("prioritised", "prioritized"),
    ("prioritises", "prioritizes"),
    ("prioritising", "prioritizing"),
    ("privatisation", "privatization"),
    ("privatisations", "privatizations"),
    ("privatise", "privatize"),
    ("privatised", "privatized"),
    ("privatises", "privatizes"),
    ("privatising", "privatizing"),
    ("programme", "program"),
    ("programmes", "programs"),
    ("publicise", "publicize"),
    ("publicised", "publicized"),
    ("publicises", "publicizes"),
    ("publicising", "publicizing"),
    ("pyjamas", "pajamas"),
    ("quarrelled", "quarreled"),
    ("quarreller", "quarreler"),
    ("quarrellers", "quarrelers"),
    ("quarrelling", "quarreling"),
    ("randomisation", "randomization"),
    ("randomisations", "randomizations"),
    ("randomise", "randomize"),
    ("randomised", "randomized"),
    ("randomiser", "randomizer"),
    ("randomisers", "randomizers"),
    ("randomises", "randomizes"),
    ("randomising", "randomizing"),
    ("rationalisation", "rationalization"),
    ("rationalisations", "rationalizations"),
    ("rationalise", "rationalize"),
    ("rationalised", "rationalized"),
    ("rationalises", "rationalizes"),
    ("rationalising", "rationalizing"),
    ("realisation", "realization"),
    ("realisations", "realizations"),
    ("realise", "realize"),
    ("realised", "realized"),
    ("realises", "realizes"),
    ("realising", "realizing"),
    ("recognisable", "recognizable"),
    ("recognise", "recognize"),
    ("recognised", "recognized"),
    ("recognises", "recognizes"),
    ("recognising", "recognizing"),
    ("reorganisation", "reorganization"),
    ("reorganisations", "reorganizations"),
    ("reorganise", "reorganize"),
    ("reorganised", "reorganized"),
    ("reorganises", "reorganizes"),
    ("reorganising", "reorganizing"),
    ("revelled", "reveled"),
    ("reveller", "reveler"),
    ("revellers", "revelers"),
    ("revelling", "reveling"),
    ("revitalise", "revitalize"),
    ("revitalised", "revitalized"),
    ("revitalises", "revitalizes"),
    ("revitalising", "revitalizing"),
    ("revolutionise", "revolutionize"),
    ("revolutionised", "revolutionized"),
    ("revolutionises", "revolutionizes"),
    ("revolutionising", "revolutionizing"),
    ("rigour", "rigor"),
    ("rigours", "rigors"),
    ("rivalled", "rivaled"),
    ("rivaller", "rivaler"),
    ("rivallers", "rivalers"),
    ("rivalling", "rivaling"),
    ("rumour", "rumor"),
    ("rumoured", "rumored"),
    ("rumouring", "rumoring"),
    ("rumours", "rumors"),
    ("sabre", "saber"),
    ("sanitisation", "sanitization"),
    ("sanitisations", "sanitizations"),
    ("sanitise", "sanitize"),
    ("sanitised", "sanitized"),
    ("sanitiser", "sanitizer"),
    ("sanitisers", "sanitizers"),
    ("sanitises", "sanitizes"),
    ("sanitising", "sanitizing"),
    ("satirise", "satirize"),
    ("satirised", "satirized"),
    ("satirises", "satirizes"),
    ("satirising", "satirizing"),
    ("saviour", "savior"),
    ("saviours", "saviors"),
    ("savour", "savor"),
    ("savoured", "savored"),
    ("savouring", "savoring"),
    ("savours", "savors"),
    ("scandalise", "scandalize"),
    ("scandalised", "scandalized"),
    ("scandalises", "scandalizes"),
    ("scandalising", "scandalizing"),
    ("sceptic", "skeptic"),
    ("sceptical", "skeptical"),
    ("scepticism", "skepticism"),
    ("scrutinise", "scrutinize"),
    ("scrutinised", "scrutinized"),
    ("scrutinises", "scrutinizes"),
    ("scrutinising", "scrutinizing"),
    ("sensitise", "sensitize"),
    ("sensitised", "sensitized"),
    ("sensitises", "sensitizes"),
    ("sensitising", "sensitizing"),
    ("serialisation", "serialization"),
    ("serialisations", "serializations"),
    ("serialise", "serialize"),
    ("serialised", "serialized"),
    ("serialiser", "serializer"),
    ("serialisers", "serializers"),
    ("serialises", "serializes"),
    ("serialising", "serializing"),
    ("signalled", "signaled"),
    ("signaller", "signaler"),
    ("signallers", "signalers"),
    ("signalling", "signaling"),
    ("skilful", "skillful"),
    ("smoulder", "smolder"),
    ("socialisation", "socialization"),
    ("socialisations", "socializations"),
    ("socialise", "socialize"),
    ("socialised", "socialized"),
    ("socialises", "socializes"),
    ("socialising", "socializing"),
    ("sombre", "somber"),
    ("specialities", "specialties"),
    ("speciality", "specialty"),
    ("spectre", "specter"),
    ("splendour", "splendor"),
    ("splendours", "splendors"),
    ("stabilisation", "stabilization"),
    ("stabilisations", "stabilizations"),
    ("stabilise", "stabilize"),
    ("stabilised", "stabilized"),
    ("stabilises", "stabilizes"),
    ("stabilising", "stabilizing"),
    ("standardisation", "standardization"),
    ("standardisations", "standardizations"),
    ("standardise", "standardize"),
    ("standardised", "standardized"),
    ("standardises", "standardizes"),
    ("standardising", "standardizing"),
    ("sterilisation", "sterilization"),
    ("sterilisations", "sterilizations"),
    ("sterilise", "sterilize"),
    ("sterilised", "sterilized"),
    ("sterilises", "sterilizes"),
    ("sterilising", "sterilizing"),
    ("stigmatise", "stigmatize"),
    ("stigmatised", "stigmatized"),
    ("stigmatises", "stigmatizes"),
    ("stigmatising", "stigmatizing"),
    ("storey", "story"),
    ("storeys", "stories"),
    ("subsidisation", "subsidization"),
    ("subsidisations", "subsidizations"),
    ("subsidise", "subsidize"),
    ("subsidised", "subsidized"),
    ("subsidises", "subsidizes"),
    ("subsidising", "subsidizing"),
    ("sulphate", "sulfate"),
    ("sulphur", "sulfur"),
    ("summarisation", "summarization"),
    ("summarisations", "summarizations"),
    ("summarise", "summarize"),
    ("summarised", "summarized"),
    ("summariser", "summarizer"),
    ("summarisers", "summarizers"),
    ("summarises", "summarizes"),
    ("summarising", "summarizing"),
    ("symbolisation", "symbolization"),
    ("symbolisations", "symbolizations"),
    ("symbolise", "symbolize"),
    ("symbolised", "symbolized"),
    ("symbolises", "symbolizes"),
    ("symbolising", "symbolizing"),
    ("sympathise", "sympathize"),
    ("sympathised", "sympathized"),
    ("sympathises", "sympathizes"),
    ("sympathising", "sympathizing"),
    ("synchronisation", "synchronization"),
    ("synchronisations", "synchronizations"),
    ("synchronise", "synchronize"),
    ("synchronised", "synchronized"),
    ("synchroniser", "synchronizer"),
    ("synchronisers", "synchronizers"),
    ("synchronises", "synchronizes"),
    ("synchronising", "synchronizing"),
    ("synthesisation", "synthesization"),
    ("synthesisations", "synthesizations"),
    ("synthesise", "synthesize"),
    ("synthesised", "synthesized"),
    ("synthesises", "synthesizes"),
    ("synthesising", "synthesizing"),
    ("systematisation", "systematization"),
    ("systematisations", "systematizations"),
    ("systematise", "systematize"),
    ("systematised", "systematized"),
    ("systematises", "systematizes"),
    ("systematising", "systematizing"),
    ("tantalise", "tantalize"),
    ("tantalised", "tantalized"),
    ("tantalises", "tantalizes"),
    ("tantalising", "tantalizing"),
    ("terrorise", "terrorize"),
    ("terrorised", "terrorized"),
    ("terrorises", "terrorizes"),
    ("terrorising", "terrorizing"),
    ("theatre", "theater"),
    ("theorise", "theorize"),
    ("theorised", "theorized"),
    ("theorises", "theorizes"),
    ("theorising", "theorizing"),
    ("tokenisation", "tokenization"),
    ("tokenisations", "tokenizations"),
    ("tokenise", "tokenize"),
    ("tokenised", "tokenized"),
    ("tokeniser", "tokenizer"),
    ("tokenisers", "tokenizers"),
    ("tokenises", "tokenizes"),
    ("tokenising", "tokenizing"),
    ("totalled", "totaled"),
    ("totaller", "totaler"),
    ("totallers", "totalers"),
    ("totalling", "totaling"),
    ("tranquillise", "tranquilize"),
    ("traumatise", "traumatize"),
    ("traumatised", "traumatized"),
    ("traumatises", "traumatizes"),
    ("traumatising", "traumatizing"),
    ("travelled", "traveled"),
    ("traveller", "traveler"),
    ("travellers", "travelers"),
    ("travelling", "traveling"),
    ("trivialisation", "trivialization"),
    ("trivialisations", "trivializations"),
    ("trivialise", "trivialize"),
    ("trivialised", "trivialized"),
    ("trivialises", "trivializes"),
    ("trivialising", "trivializing"),
    ("tumour", "tumor"),
    ("tumours", "tumors"),
    ("tunnelled", "tunneled"),
    ("tunneller", "tunneler"),
    ("tunnellers", "tunnelers"),
    ("tunnelling", "tunneling"),
    ("tyre", "tire"),
    ("tyres", "tires"),
    ("unauthorised", "unauthorized"),
    ("uncategorised", "uncategorized"),
    ("unionisation", "unionization"),
    ("unionisations", "unionizations"),
    ("unionise", "unionize"),
    ("unionised", "unionized"),
    ("unionises", "unionizes"),
    ("unionising", "unionizing"),
    ("unlabelled", "unlabeled"),
    ("unravelled", "unraveled"),
    ("unraveller", "unraveler"),
    ("unravellers", "unravelers"),
    ("unravelling", "unraveling"),
    ("unrecognisable", "unrecognizable"),
    ("unrecognised", "unrecognized"),
    ("urbanisation", "urbanization"),
    ("urbanisations", "urbanizations"),
    ("urbanise", "urbanize"),
    ("urbanised", "urbanized"),
    ("urbanises", "urbanizes"),
    ("urbanising", "urbanizing"),
    ("utilisation", "utilization"),
    ("utilisations", "utilizations"),
    ("utilise", "utilize"),
    ("utilised", "utilized"),
    ("utiliser", "utilizer"),
    ("utilisers", "utilizers"),
    ("utilises", "utilizes"),
    ("utilising", "utilizing"),
    ("valour", "valor"),
    ("valours", "valors"),
    ("vandalisation", "vandalization"),
    ("vandalisations", "vandalizations"),
    ("vandalise", "vandalize"),
    ("vandalised", "vandalized"),
    ("vandalises", "vandalizes"),
    ("vandalising", "vandalizing"),
    ("vapour", "vapor"),
    ("vapoured", "vapored"),
    ("vapouring", "vaporing"),
    ("vapours", "vapors"),
    ("verbalise", "verbalize"),
    ("verbalised", "verbalized"),
    ("verbalises", "verbalizes"),
    ("verbalising", "verbalizing"),
    ("victimisation", "victimization"),
    ("victimisations", "victimizations"),
    ("victimise", "victimize"),
    ("victimised", "victimized"),
    ("victimises", "victimizes"),
    ("victimising", "victimizing"),
    ("vigour", "vigor"),
    ("vigours", "vigors"),
    ("visualisation", "visualization"),
    ("visualisations", "visualizations"),
    ("visualise", "visualize"),
    ("visualised", "visualized"),
    ("visualiser", "visualizer"),
    ("visualisers", "visualizers"),
    ("visualises", "visualizes"),
    ("visualising", "visualizing"),
    ("vocalisation", "vocalization"),
    ("vocalisations", "vocalizations"),
    ("vocalise", "vocalize"),
    ("vocalised", "vocalized"),
    ("vocalises", "vocalizes"),
    ("vocalising", "vocalizing"),
    ("vulgarise", "vulgarize"),
    ("vulgarised", "vulgarized"),
    ("vulgarises", "vulgarizes"),
    ("vulgarising", "vulgarizing"),
    ("whilst", "while"),
    ("wilful", "willful"),
    ("wilfully", "willfully"),
    ("yoghurt", "yogurt"),
];

const STANDARD_IDENTIFIERS: &[(&str, &str)] = &[
    (
        "labelledBy",
        "the property that sets the ARIA attribute `aria-labelledby`. The \
         accessibility standard fixes that spelling, and a screen reader looks \
         for exactly those bytes",
    ),
    (
        "labelledby",
        "the ARIA attribute `aria-labelledby` as it is written in the markup \
         and in the built bundle",
    ),
];

const ALLOWED: &[(&str, &str, usize, &str)] = &[
    (
        "crates/resolute/THIRD-PARTY-LICENSES",
        "licence",
        1,
        "a dependency's own licence text, reproduced exactly as its authors wrote it, \
         because a notice that rewords the license it carries is not that license",
    ),
    (
        "crates/resolute/src/mcp/stdio.rs",
        "cancelled",
        3,
        "`notifications/cancelled` is a method name the Model Context Protocol \
         defines. A server matches the bytes it was given, so the spelling \
         belongs to the protocol rather than to this tree",
    ),
    (
        "crates/resolute/tests/internal_reference_gate.rs",
        "colour",
        1,
        "one alternative of a pattern that reads prose a contributor wrote. It \
         has to match either spelling to find what it is looking for",
    ),
    (
        "crates/resolute/tests/internal_reference_gate.rs",
        "judgement",
        1,
        "one alternative of a pattern that reads prose a contributor wrote. It \
         has to match either spelling to find what it is looking for",
    ),
    (
        "crates/resolute/tests/sessions_clean_gate.rs",
        "totalling",
        1,
        "the spelling that gate holds off the screen. Naming it is how the \
         assertion works",
    ),
    (
        "crates/resolute/src/chronicle/export.rs",
        "notarised",
        1,
        "one of the words the export may not use about itself, listed in both \
         spellings so either one is caught",
    ),
];

const SELF: &str = "crates/resolute/tests/us_spelling_gate.rs";

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn published_paths() -> Vec<String> {
    shipping::paths()
}

fn american_for(word: &str) -> Option<&'static str> {
    BRITISH
        .iter()
        .find(|(british, _)| *british == word)
        .map(|(_, american)| *american)
}

fn spelled_by_a_standard(run: &str) -> bool {
    STANDARD_IDENTIFIERS
        .iter()
        .any(|(identifier, _)| *identifier == run)
}

fn runs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn pieces(run: &str) -> Vec<String> {
    let chars: Vec<char> = run.chars().collect();
    let mut out = Vec::new();
    let mut start = 0usize;
    for index in 1..chars.len() {
        let previous = chars[index - 1];
        let this = chars[index];
        let next = chars.get(index + 1).copied();
        let after_lower = previous.is_ascii_lowercase() && this.is_ascii_uppercase();
        let before_word = previous.is_ascii_uppercase()
            && this.is_ascii_uppercase()
            && next.is_some_and(|c| c.is_ascii_lowercase());
        if after_lower || before_word {
            out.push(chars[start..index].iter().collect::<String>());
            start = index;
        }
    }
    out.push(chars[start..].iter().collect::<String>());
    out
}

fn british_words_in(text: &str) -> BTreeMap<String, usize> {
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for run in runs(text) {
        if spelled_by_a_standard(&run) {
            continue;
        }
        for piece in pieces(&run) {
            let word = piece.to_ascii_lowercase();
            if american_for(&word).is_some() {
                *found.entry(word).or_insert(0) += 1;
            }
        }
    }
    found
}

fn readable_tree() -> Vec<(String, String)> {
    let root = repository();
    let mut out = Vec::new();
    for rel in published_paths() {
        if rel == SELF {
            continue;
        }
        if let Some(text) = reads::must_read_text(&root.join(&rel)) {
            out.push((rel, text));
        }
    }
    assert!(
        out.len() >= 400,
        "only {} tracked files could be read as text, which cannot be this \
         repository. The walk has stopped seeing something.",
        out.len()
    );
    for required in [
        "README.md",
        "SECURITY.md",
        "ARCHITECTURE.md",
        "crates/resolute/docs/manual.md",
        "crates/resolute/src/main.rs",
        "crates/resolute/assets/dashboard/assets/index.js",
        "dashboard/src/components/Switch.tsx",
    ] {
        assert!(
            out.iter().any(|(rel, _)| rel == required),
            "{required} is not in the walk, so this gate cannot see it"
        );
    }
    out
}

fn permitted(rel: &str, word: &str) -> usize {
    ALLOWED
        .iter()
        .find(|(path, british, ..)| *path == rel && *british == word)
        .map(|(.., count, _)| *count)
        .unwrap_or(0)
}

#[test]
fn every_published_file_spells_it_the_american_way() {
    let mut wrong = Vec::new();
    for (rel, text) in readable_tree() {
        for (word, count) in british_words_in(&text) {
            let allowed = permitted(&rel, &word);
            if count > allowed {
                let american = american_for(&word).expect("the word came from the table");
                wrong.push(format!(
                    "{rel}: `{word}` appears {count} time(s), permitted {allowed}. \
                     Write `{american}`."
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "\n\nThis tree publishes in American English, and these do not:\n\n  {}\n\n\
         A word that has to keep the other spelling - because a protocol, a \
         standard or a pattern that reads somebody else's prose fixes it - goes \
         in ALLOWED or STANDARD_IDENTIFIERS with the reason beside it.\n",
        wrong.join("\n  ")
    );
}

#[test]
fn an_allowance_that_no_longer_matches_fails() {
    let tree = readable_tree();
    for (path, word, count, why) in ALLOWED {
        let text = tree
            .iter()
            .find(|(rel, _)| rel == path)
            .map(|(_, text)| text)
            .unwrap_or_else(|| {
                panic!(
                    "ALLOWED permits {count} `{word}` in {path}, and no such file is \
                     tracked. The row cannot be checked, so it stands for nothing. \
                     Delete it or point it at where the word went."
                )
            });
        let found = british_words_in(text).get(*word).copied().unwrap_or(0);
        assert!(
            found > 0,
            "ALLOWED permits {count} `{word}` in {path} and the file holds none. The \
             reason it was permitted - {why} - no longer describes anything, so \
             the row outlives what it excused. Delete it."
        );
    }
}

#[test]
fn a_standard_identifier_that_is_gone_fails() {
    let tree = readable_tree();
    for (identifier, why) in STANDARD_IDENTIFIERS {
        let present = tree
            .iter()
            .any(|(_, text)| runs(text).iter().any(|run| run == identifier));
        assert!(
            present,
            "`{identifier}` is exempt because it is {why}, and it appears nowhere \
             in the tree. The exemption outlives what it excused. Delete it."
        );
    }
}

#[test]
fn control_a_british_spelling_is_reported() {
    let planted = "fn the_colour_is_normalised() { let organisation = 1; }";
    let found = british_words_in(planted);
    for word in ["colour", "normalised", "organisation"] {
        assert!(
            found.contains_key(word),
            "the walk did not see `{word}` in {planted:?}, so a clean run over \
             the tree proves nothing"
        );
    }
}

#[test]
fn control_an_american_spelling_is_not_reported() {
    let planted = "fn the_color_is_normalized() { let organization = 1; let analyst = 2; \
                   let analysis = 3; let cancellation = 4; let archaeology = 5; }";
    assert!(
        british_words_in(planted).is_empty(),
        "the walk called American text British: {:?}",
        british_words_in(planted)
    );
}

#[test]
fn the_splitter_reaches_inside_an_identifier() {
    assert_eq!(pieces("normaliseFirst"), vec!["normalise", "First"]);
    assert_eq!(pieces("HTTPColourBand"), vec!["HTTP", "Colour", "Band"]);
    assert_eq!(runs("FAVOURITE_CAP"), vec!["FAVOURITE", "CAP"]);
    assert!(british_words_in("let favouriteCount = 1;").contains_key("favourite"));
    assert!(british_words_in("const FAVOURITE_CAP: usize = 10;").contains_key("favourite"));
}

#[test]
fn a_standard_identifier_is_passed_over_whole_and_its_parts_are_not() {
    assert!(british_words_in("<button aria-labelledby={id} />").is_empty());
    assert!(british_words_in("const labelledBy = id;").is_empty());
    assert!(
        british_words_in("const labelledRow = id;").contains_key("labelled"),
        "the exemption is wider than the identifier it names"
    );
}

#[test]
fn no_entry_in_the_table_asks_for_the_word_it_already_is() {
    for (british, american) in BRITISH {
        assert_ne!(
            british, american,
            "`{british}` maps to itself, so the table can never be satisfied"
        );
        assert!(
            american_for(american).is_none(),
            "`{american}` is offered as the American form of `{british}` and is \
             itself listed as British, so the two rows contradict each other"
        );
    }
}
