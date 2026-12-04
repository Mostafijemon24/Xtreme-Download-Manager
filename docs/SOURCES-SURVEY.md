# Download sources: what was checked, and what happened

XDM reads video and music sites through the yt-dlp engine (see
[YOUTUBE-AND-MEDIA.md](YOUTUBE-AND-MEDIA.md)). yt-dlp 2026.11.23 lists **1751 sources**
(its "extractors": one per site, or per kind of page on a site). This page records what
happened when every one of them that can be checked was read **through XDM itself**.

The full result for every source is in [`sources-survey.json`](sources-survey.json).

## How it was checked

- yt-dlp's own test suite carries one public reference link for 1631 of the 1751 sources.
  120 sources have none (most are sign-in-only services, search prefixes or
  internal helpers), so they could not be checked at all.
- Each link went through XDM's real analysis (`Core::analyze`, the same code the Add URL
  window uses): `tests/sources.rs`.
- When XDM listed download options through the engine, the first bytes of the best option
  were really fetched with the same format choice XDM would use (yt-dlp's `--test` mode:
  the first ~10 KB or the first fragment). "Downloaded" below means bytes arrived.
- Nothing was signed in. No cookies, accounts, proxies or VPN were used.
- One network (a home connection in Bangladesh), one day (4 December 2026), yt-dlp 2026.11.23,
  macOS on Apple silicon.

**Read the numbers with that in mind.** A success is real: XDM read the link and data
arrived. A failure only says *that reference link* could not be read *from here, today*.
Many of yt-dlp's reference links are years old and the videos are gone; many sites answer
only in their own country or only to signed-in visitors. A failed link does not prove the
site is unsupported, and a site that failed here may work for another link or from
another country.

## Result

| Outcome | Sources |
|---|---:|
| **Downloaded**: options listed and the first bytes fetched | **358** |
| **List read**: a playlist, channel, series or search page, with its items | **199** |
| Options listed, but the sample fetch failed | 27 |
| Read by XDM's own page reader instead of the engine | 74 |
| Offered as a plain file | 5 |
| Not read | 968 |
| No public reference link, so not checked | 120 |
| Total | 1751 |

Read by the yt-dlp engine through XDM: **584 of 1631** checked sources
(36%).

### Why the others were not read

| Reason (from the answer XDM or yt-dlp gave) | Sources |
|---|---:|
| The site changed and yt-dlp's reader for it is out of date | 283 |
| The reference link is gone (deleted, expired, 404) | 233 |
| The site could not be reached (no such address, bad certificate, time-out) | 128 |
| The site turns away download tools (HTTP 403/429, bot check) | 100 |
| Needs an account or a paid subscription | 82 |
| A live broadcast: XDM downloads finished recordings only | 44 |
| The list exists but came back empty | 38 |
| Not a web address (yt-dlp's own search or id prefixes such as `ytsearch:`) | 20 |
| Only available in another country | 19 |
| DRM-protected: refused by design | 1 |
| Other | 20 |

122 of the 968 are sources yt-dlp itself marks "currently broken".

Of the unread sources, 65 are XDM's own decisions (no live
streams, no DRM, web addresses only). All the others are answers that come from the site
or from yt-dlp, and are the same with yt-dlp on its own.

The 27 "sample fetch failed" sources listed their qualities correctly; the media
server then refused or failed the download itself (11 site blocks tools, 6 site unreachable, 6 link gone, 3 extractor out of date, 1 other).

## What the survey changed in XDM

The survey was also a test of XDM, and it found three defects, all fixed and re-checked:

1. **Lists whose items have no web address.** Some sites (Audius, CBC, NRK, SVT, SonyLIV
   and others) list their items under their own short addresses such as `audius:aNzxr`.
   XDM dropped those items and reported the list as empty. They are now kept, and each
   download is recorded under the list's address. 12 lists that read as empty now read
   correctly, and a track fetched this way was downloaded.
2. **Player addresses that are not web pages.** A link to a player script or feed
   (JW Player, Cloudflare Stream, Zype, Spreaker, Simplecast, MediaWorks) was offered as a
   plain file. XDM now asks the engine first; 6 such sources went from "plain file" to
   "downloaded".
3. **An empty list said "XDM can't read it".** It now says the site returned no items.

Before the survey, a web page was read by XDM's own page reader first, and the engine was
only asked when that found nothing. For sites yt-dlp knows, XDM now asks the engine first:
it lists every real quality, where the page itself often shows one preview file.

## Well-known sites in this run

| Site | Result here |
|---|---|
| YouTube (video, clip, youtu.be) | Downloaded |
| Facebook | Downloaded |
| Dailymotion, SoundCloud, Bandcamp, Mixcloud | Downloaded |
| BiliBili, Niconico, Weibo, VK | Downloaded |
| Twitch (recorded videos), Streamable, Loom, Imgur, Pinterest, LinkedIn | Downloaded |
| Google Drive, Dropbox (shared videos) | Downloaded |
| TikTok | Qualities listed; the download itself was refused (HTTP 403) from this network |
| Instagram, Reddit, Douyin | Asked for a sign-in |
| Vimeo, Rumble, Tumblr | Turned the request away (HTTP 403) from this network |
| X (Twitter), Kick recordings, Zoom, ESPN | The reference link could not be read any more (removed or changed) |
| Netflix, Disney+, Prime Video, Spotify, Apple Music | DRM: XDM refuses these by design (they are not part of the survey) |

During earlier testing on the same day YouTube started asking this network to "sign in to
confirm you're not a bot" after many requests in a row, and stopped asking some hours
later. XDM now explains that message when it appears.

Sites that ask for a sign-in can be used by sending the page from a signed-in browser with
the XDM extension, or by choosing a browser under Settings → Video & audio → Sign-in.
**That path was not tested in this survey.**

## The sources, by outcome

### Downloaded (358)

ABC, AbcNewsVideo, ABCOTVS, ACast, AcFunVideo, AdobeTVVideo, AeonCo, AlJazeera, AltCensored, AMCNetworks, AmericasTestKitchen, Ant1NewsGrEmbed, APA, ApplePodcasts, ARDAudiothek, Arnes, AsobiChannel, AtresPlayer, AudioBoom, AudiodraftCustom, AudiodraftGeneric, Audius, AZMedien, Bandcamp, BandcampWeekly, Bandlab, BeaconTv, BiliBili, BilibiliAudio, BiliBiliBangumi, BilibiliCheese, BiliBiliDynamic, BilibiliPlaylist, BitChute, Bitmovin, Blerp, Boosty, Box, BoxCastVideo, Bpb, BreitBart, BrightcoveLegacy, Bundesliga, Bundestag, BunnyCdn, Canalsurmas, CBCGem, CBCListen, CBCPlayer, CCC, CCMA, CCTV, CGTN, CharlieRose, Chilloutzone, CHZZKVideo, CloudflareStream, Clyp, CNBCVideo, CNN, CookingChannel, Coub, CrooksAndLiars, CultureUnplugged, CuriosityStream, DacastVOD, DailyMail, Dailymotion, DctpTv, Democracynow, Digiteka, DiscoveryLife, DLF, Dropbox, DRTV, Dumpert, DVTV, EggheadLesson, Eggs, ElTreceTV, Embedly, Epoch, Erocast, ERRArhiiv, ERRJupiter, Expressen, Facebook, FacebookAds, FacebookPluginsVideo, FacebookReel, Fathom, Faulio, FC2, FilmArchiv, FilmOn, FiveTV, Formula1, FoxNews, FoxNewsArticle, FoxNewsVideo, FrancaisFacile, FranceCulture, FranceTVInfo, Freesound, FuyinTV, Gaia, GameJolt, Gaskrank, Germanupa, Gettr, GlobalPlayerAudioEpisode, GlobalPlayerVideo, Globo, Glomex, GMANetworkVideo, GoDiscovery, GodResource, Golem, GoogleDrive, Harpodeon, HearThisAt, HellPorno, HGTVUsa, HitRecord, Holodex, HRFernsehen, HuyaVideo, Hypem, IchinanaLiveVOD, IdagioTrack, IflixEpisode, IHeartRadio, Imgur, ImgurGallery, Ina, InfoQ, Internazionale, InvestigationDiscovery, Jamendo, JioSaavnShow, JioSaavnSong, JTBC, JWPlatform, Kaltura, Kenh14Video, KickClip, KickStarter, Kommunetv, KTH, LA7, LBRY, LEGO, Libsyn, LinkedIn, Liputan6, Livestreamfails, Loom, LRTRadio, LRTVOD, Maariv, MagellanTV, MangomoloVideo, Masters, MatchiTV, MBN, MedalTV, Mediaite, Medialaan, MediaStream, MediaWorksNZVOD, Medici, Megaphone, MGTV, MicrosoftLearnEpisode, Mir24Tv, MixchMovie, Mixcloud, MLB, MLBVideo, MLSSoccer, Mux, MySpace, NascarClassics, NBCNews, NBCStations, Nebula, NestClip, NetEaseMusic, NetEaseMusicMv, NetEaseMusicProgram, Nexx, NFL, Niconico, NineGag, NineNow, NobelPrize, NowCanal, Nowness, NRK, NRKRadioPodkast, NRKTV, NRKTVEpisode, NTSLive, Nuvid, NYTimes, NZHerald, Odnoklassniki, Omnyfm, OneFootball, OnePlacePodcast, Onsen, Opencast, OpenRecCapture, OutsideTV, PalcoMP3, PalcoMP3Video, Panopto, ParliamentLiveUK, Parlview, Patreon, PeerTube, PGATour, Piapro, PicartoVod, Piksel, Pinterest, Podchaser, PornTop, PrankCast, PrankCastPost, RaiCultura, RaiNews, RaiPlay, RaiPlaySound, RaiSudtirol, RCS, RCSEmbeds, RCSVarious, RedGifs, ReverbNation, RinseFM, RottenTomatoes, RTP, RTVEALaCarta, RTVEAudio, RTVS, RTVSLO, RumbleEmbed, Rutube, RutubeEmbed, S4C, ScienceChannel, Screencast, ScreenRec, ScrippsNetworks, Sen, SenateISVP, Servus, SharePoint, ShowRoomVod, ShugiinItvVod, Simplecast, SimplecastEpisode, Sohu, SohuV, SonyLIV, Soundcloud, SouthPark, SouthParkCoUk, SovietsCloset, Spiegel, Spreaker, SproutVideo, SRGSSRPlay, StacommuVOD, SteamCommunity, Streaks, Streamable, StreamCZ, StreetVoice, Teamcoco, TeamTreeHouse, TedEmbed, TedTalk, TelegramEmbed, TheChosen, TheHighWire, TheWeatherChannel, ThisVid, ThisVidPlaylist, ThreeQSDN, TMZ, TokFMPodcast, Toutiao, TrtCocukVideo, Truth, TuneInPodcastEpisode, TV5UnisVideo, TVANouvelles, TVC, TVIPlayer, Tvo, TVOpenGrEmbed, TVOpenGrWatch, Tvw, TwentyThreeVideo, TwitchClips, TwitchVod, TwitterBroadcast, TwitterEvent, TwitterSpaces, UlizaPortal, UMGDe, Vbox7, Videa, VideoPress, VidLii, Vidly, Vidyard, Visir, VK, VKPlay, Vocaroo, VQQVideo, WashingtonPost, WDRElefant, WebOfStories, Weibo, WeiboUser, WeiboVideo, Weverse, WeverseMedia, WeverseMoment, Whyp, WSJ, WyborczaPodcast, WykopDig, WykopDigComment, WykopPost, XHamster, Ximalaya, XVideos, XXXYMovies, Yappy, Yfanefa, YleAreena, YouJizz, Youtube, YoutubeClip, YoutubeConsentRedirect, YoutubeYtBe, Zapiks, ZDF, ZDFChannel, ZenYandex, Zhihu, ZoomClips, Zype

### List read (199)

AbemaTVTitle, ACastChannel, AfreecaTVCatchStory, AfreecaTVUser, AllstarProfile, AmazonStore, AmericasTestKitchenSeason, ARDAudiothekPlaylist, ArteTVPlaylist, AsobiChannelTagURL, AudiusPlaylist, AudiusProfile, BaiduVideo, BandcampAlbum, BandcampUser, BandlabPlaylist, BBC, BBCCoUkIPlayerGroup, BFMTVArticle, BiliBiliBangumiMedia, BiliBiliBangumiSeason, BilibiliCollectionList, BilibiliSeriesList, BilibiliSpaceAudio, BiliIntlSeries, BitChuteChannel, BrightcoveNew, CBC, CBCGemPlaylist, CBSLocalArticle, CCCPlaylist, CuriosityStreamCollections, CuriosityStreamSeries, DacastPlaylist, DailymotionPlaylist, DailymotionUser, DLFCorpus, DropoutSeason, DRTVSeason, DRTVSeries, EggheadCourse, EggsArtist, EroProfileAlbum, FloatplaneChannel, FrontendMastersCourse, GameJoltGame, GameJoltGameSoundtrack, GeniusLyrics, GlobalPlayerAudio, GloboArticle, HollywoodReporterPlaylist, HungamaAlbumPlaylist, IdagioAlbum, IdagioPersonalPlaylist, IdagioPlaylist, IdagioRecording, IflixSeries, IHeartRadioPodcast, Iltalehti, ImgurAlbum, ITVBTCC, IwaraPlaylist, IwaraUser, JamendoAlbum, JioSaavnAlbum, JioSaavnArtist, JioSaavnPlaylist, JioSaavnShowPlaylist, JTBCProgram, Kenh14Playlist, KickClips, KickVideos, KikaPlaylist, LBRYChannel, LBRYPlaylist, LecturioCourse, LeFigaroVideoSection, LocipoPlaylist, LoomFolder, MailRuMusicSearch, MaveChannel, MicrosoftLearnPlaylist, MindsChannel, MindsGroup, MixcloudPlaylist, MixcloudUser, Monstercat, MySpaceAlbum, N1InfoI, NateProgram, NebulaChannel, NebulaSeason, NekoHacker, NetEaseMusicDjRadio, NetEaseMusicList, NetEaseMusicSinger, NFLArticle, NhkRadioNewsPage, NhkRadiru, NhkVodProgram, NiconicoChannel, NiconicoPlaylist, NiconicoSeries, NownessPlaylist, NownessSeries, NRKTVSeason, NRKTVSeries, OmnyfmPlaylist, OmnyfmShow, OnDemandKoreaProgram, OneNewsNZ, OpenRecChannelSearch, PacktPubCourse, PalcoMP3Artist, PanoptoList, PanoptoPlaylist, PatreonCampaign, PeerTubePlaylist, PhilharmonieDeParis, PinterestCollection, PolskieRadio, PolskieRadioPodcastList, Pyvideo, QQMusicAlbum, QQMusicPlaylist, QQMusicSinger, QQMusicToplist, RaiPlayPlaylist, RaiPlaySoundPlaylist, RayWenderlichCourse, RedGifsSearch, RedGifsUser, RinseFMArtistPlaylist, RokfinChannel, RokfinStack, RozhlasVltava, RTVEProgram, RTVSLOShow, RutubeChannel, RutubePerson, RutubePlaylist, RutubeTags, SaucePlusChannel, ShahidShow, SimplecastPodcast, Skeb, SkySportsNews, SonyLIVSeries, SoundcloudPlaylist, SoundcloudRelated, SoundcloudSet, SoundcloudTrackStation, SoundcloudUser, SoundcloudUserPermalink, SovietsClosetPlaylist, SpankBangPlaylist, SpreakerShow, Steam, SVTSeries, TapTapApp, TapTapAppIntl, TapTapMoment, TapTapPostIntl, TBSJPPlaylist, TedPlaylist, TedSeries, TheSun, ThisVidMember, TikTokUser, TokFMAudition, TuneInPodcast, TV2HuSeries, TV8ItPlaylist, TVPVODSeries, TvwNews, TwitCastingUser, TwitchCollection, TwitchVideos, TwitchVideosClips, TwitchVideosCollections, VidioPremier, VimeoAlbum, VimeoChannel, VimeoGroups, VimeoLikes, VimeoUser, ViMPPlaylist, VolejTVCategoryPlaylist, VolejTVClubPlaylist, VrSquareChannel, VrSquareSearch, WashingtonPostArticle, WebOfStoriesPlaylist, WistiaPlaylist, XHamsterUser, YappyProfile, YoutubeMusicSearchURL, YoutubeSearchURL, ZenYandexChannel

### Options listed, sample fetch failed (27)

Allstar, BFMTV, BioBioChileTV, FOX9News, Funk, IchinanaLiveClip, IndavideoEmbed, Lecturio, MailRuMusic, Mave, Mojevideo, MyVideoGe, Netzkino, On24, PacktPub, PornHub, PremiershipRugby, RadioCanadaAudioVideo, Rozhlas, Sapo, Sina, SouthParkComBr, ThisAmericanLife, TikTok, TVPVODVideo, XNXX, YoutubeWebArchive

### Read by XDM's own page reader (74)

For these the engine's reader for the site failed, and XDM found a video or audio file
published on the page itself. Whether that file is the page's main video was not checked.

AbcNews, ArchiveOrg, Art19, AtScaleConfEvent, BBCCoUk, Bild, BuzzFeed, CamFMShow, Canal1, CBSLocal, Clipchamp, CNNIndonesia, CPAC, CroatianFilm, CSpan, DigitalConcertHall, DrTalks, DRTVLive, DW, EpiconSeries, FiveThirtyEight, Flickr, FOX, Freespeech, GediDigital, Generic, Huajiao, IGNVideo, IPrimaCNN, KelbyOne, Lecture2Go, MassengeschmackTV, Metacritic, MirrorCoUK, MTVUutisetArticle, N1InfoAsset, NBCSports, NewsPicks, NoicePodcast, NRKPlaylist, NYTimesCooking, NYTimesCookingRecipe, NZZ, OfTV, PeerTV, PodbayFM, PodbayFMChannel, PRXSeries, RadioRadicale, RayWenderlich, RTDocumentry, RTDocumentryPlaylist, RTNews, Rule34Video, SampleFocus, SkyItVideo, Smotrim, SmotrimAudio, SmotrimLive, SmotrimPlaylist, SnapchatSpotlight, StarTrek, Substack, Telemundo, TheGuardianPodcast, ViceArticle, WDRPage, Webcamerapl, Wikimedia, WinSportsVideo, WWE, Yahoo, YandexVideo, YouPorn

### Needs an account (82)

AfreecaTV, AnimalPlanet, BilibiliCheeseSeason, BilibiliWatchlater, BrilliantpalaClasses, BrilliantpalaElearn, Cybrary, CybraryCourse, DangalPlay, DangalPlaySeason, DestinationAmerica, DiscogsReleasePlaylist, Douyin, Dropout, FacebookRedirectURL, Floatplane, GameDevTVDashboard, GoPlay, HotStar, HotStarSeries, Instagram, InstagramStory, IPrima, Iwara, Ixigua, LaXarxaMes, LearningOnScreen, LinkedInEvents, LinkedInLearning, LinkedInLearningCourse, MixchArchive, MLBTV, NationalGeographicTV, NBCSportsStream, NebulaClass, NFLPlusEpisode, NFLPlusReplay, NhkForSchoolBangumi, NhkForSchoolProgramList, OpenRec, Peloton, PelotonLive, PlaySuisse, PokerGo, PokerGoCollection, PRXAccount, PRXStory, QDance, QQMusic, RadLiveChannel, Reddit, Reuters, SaucePlus, SoftWhiteUnderbelly, StacommuLive, StagePlusVODConcert, Subsplash, SubsplashPlaylist, TennisTV, TheaterComplexTownPPV, TheaterComplexTownVOD, TravelChannel, VidioLive, VidsIo, ViewLift, ViewLiftEmbed, VimeoEvent, VimeoOndemand, VimeoPro, VTM, WatchESPN, WeverseLive, WeverseLiveTab, WeverseMediaTab, WrestleUniversePPV, WrestleUniverseVOD, WSJArticle, Zaiko, ZaikoETicket, Zan, Zattoo, ZingMp3

### Turned download tools away from this network (100)

AbemaTV, ADN, ADNSeason, AsobiStage, Beatport, BilibiliSpaceVideo, BTVPlus, CDA, CDAFolder, Cellebrite, CrowdBunker, CrowdBunkerChannel, DaystarClip, DeuxM, DeuxMNews, DigitallySpeaking, Digiview, Ebay, Elonet, ESPNCricInfo, Fczenit, Fifa, Folketinget, FoxSports, Fptplay, Gab, GameSpot, GameStar, Groupon, Heise, Hungama, Inc, Joj, Kicker, Lcp, LibraryOfCongress, ListenNotes, LSMLREmbed, LSMLTVEmbed, LSMReplay, Markiza, MarkizaPage, MicrosoftBuild, Minds, MujRozhlas, MuseScore, NBA, Newgrounds, NewgroundsPlaylist, NewgroundsUser, NFHSNetwork, NhkRadiruLive, Nova, NovaEmbed, NovaPlay, Npr, NTVCoJpCU, NubilesPorn, NYTimesArticle, OlympicsReplay, Phoenix, PlayerFm, PlutoTV, PolsatGo, PornTube, RTRFM, Rumble, RumbleChannel, Safari, Screencastify, SenateGov, SkyIt, SkyItArte, SkyNews, SkyNewsStory, SkySports, SlidesLive, Sport5, STVPlayer, TeleBruxelles, Telecinco, Telewebion, TF1, TheChosenGroup, TheGuardianPodcastPlaylist, TheStar, Tumblr, TV24UAVideo, TV2Hu, TV8It, TV8ItLive, TVANouvellesArticle, TVN24, TwentyFourSevenSports, URPlay, VideoKenPlayer, Vimeo, ViuOTT, ViuOTTIndonesia, YapFiles

### Only in another country (19)

ArteTV, ArteTVEmbed, BiliIntl, BravoTV, HollywoodReporter, Mediaset, Moviepilot, Mxplayer, MxplayerRedirect, MxplayerSeason, MxplayerShow, NBCOlympics, QQMusicVideo, Rai, SouthParkDe, SouthParkEs, SouthParkLat, SVTPlay, TV5Unis

### Live only (44)

AfreecaTVLive, BFMTVLive, Bigo, BiliLive, Camsoda, CBCGemLive, CBSLocalLive, CBSNewsLive, Chaturbate, CtsNews, FC2Live, FirstTVLive, FranceTVSite, GBNews, GlobalPlayerLive, GlobalPlayerLivePlaylist, GoodGame, HuyaLive, IchinanaLive, Ivideon, Kick, LRTStream, MainStreaming, MatchTV, Mixch, Nest, PandaTv, Picarto, RaiPlayLive, RaiPlaySoundLive, RoyaLive, RTVCKaltura, RTVCPlay, SteamCommunityBroadcast, TikTokLive, TuneInEmbed, TuneInShortener, TuneInStation, TvwTvChannels, TwitCastingLive, TwitchStream, VKPlayLive, YoutubeTab, ZingMp3LiveRadio

The remaining groups (out-of-date readers, dead reference links, unreachable sites, empty
lists, no reference link) are listed source by source in `sources-survey.json`.

## Running it again

```
git clone --depth 1 --branch <yt-dlp version> https://github.com/yt-dlp/yt-dlp /tmp/yt-dlp
python3 scripts/list-ytdlp-sources.py /tmp/yt-dlp /tmp/sources.json
XDM_SOURCES_JSON=/tmp/sources.json XDM_SOURCES_OUT=/tmp/survey.jsonl \
  cargo test --test sources -- --ignored --nocapture
python3 scripts/summarise-sources-survey.py /tmp/survey.jsonl /tmp/sources.json docs/sources-survey.json
```

It takes about 20 minutes with 10 links at a time, contacts every site once or twice, and
can be stopped and continued (links already in the output file are skipped). `XDM_YTDLP`
points it at a yt-dlp program; without it XDM installs its own copy first.
