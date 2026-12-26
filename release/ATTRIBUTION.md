# Claysong Attribution and Upstream Credits

Claysong is an Android native recompilation launcher and runtime packaging for a
time-travelling fantasy adventure with a magic clay flute. It is distributed under
the GNU General Public License v3.0 or later (GPL-3.0-or-later).

## Thank You to Upstream Projects

Claysong builds directly on the remarkable engineering work of the upstream
recompilation and open-source graphics communities, especially Hookshot, Longshot,
HeyListen, ARM_Linux_Longshot, Mesa/Turnip, and their many contributors. Every
SPDX header, copyright notice, and GPL-3.0 license obligation is preserved across
our public release snapshots.

## Upstream Repositories Indexed

| Project | Unique Contributors Indexed |
|---|---|
| Hookshot | 76 |
| Longshot | 264 |
| HeyListen | 145 |
| ARM_Linux_Longshot | 244 |

## Third-Party Components and Notices

| Component | License | Role |
|---|---|---|
| suyu | GPL-3.0-or-later | Upstream emulation and shader architecture foundations |
| eden | GPL-3.0-or-later | Graphics, Android platform, and GPU driver integration work |
| sirit | BSD-3-Clause (every source file); folder license files AGPL-3.0 and GPL-3.0 (Eden fork), treated as AGPL-3.0 | SPIR-V shader emitter, see the License Notes below |
| AMD FidelityFX (FSR API headers, FSR 3.1 GPU sources) | MIT (the AMD SDK licence lists these files under its MIT section) | Spatial and temporal upscaling passes |
| Qualcomm SGSR | BSD-3-Clause | Snapdragon Game Super Resolution mobile upscaling |
| libadrenotools | BSD-2-Clause | Adreno custom Vulkan driver loading on Android |
| Mesa / Turnip | MIT | Open-source Vulkan driver for Qualcomm Adreno GPUs |
| SDL2 | Zlib | Cross-platform input, windowing, and gamepad support |
| Noto Fonts | OFL-1.1 | Open-license UI typography |

## License Notes

- sirit (`gpu/vk/sirit/` in the engine source): every source file is BSD-3-Clause (sirit 2019), while the folder
  carries the AGPL-3.0 (`LICENSE`) and GPL-3.0 (`LICENSE.txt`) files of Eden's fork. The release treats the folder
  as AGPL-3.0, the strictest reading. GPL-3.0 section 13 allows combining GPL-3.0 code with AGPL-3.0 code, so the
  whole distribution stays GPL-3.0-or-later. Consequences: the AGPL-3.0 text ships with the source and the APK
  (`licenses/sirit-AGPL-3.0.txt`), the sirit part keeps its AGPL-3.0 terms, including section 13 (offering the
  source to users who interact with a modified version over a network; Claysong has no such network service),
  and no part of the distribution may be GPL-2.0-only.
- AMD FidelityFX: `third_party/fidelityfx/LICENSE.md` is AMD's SDK licence. Its binary-only terms cover the SDK's
  other files; the four vendored headers (`ffx_api.h`, `ffx_api_types.h`, `vk/ffx_api_vk.h`, `ffx_upscale.h`) are
  listed in its MIT section and carry the MIT header. `third_party/fidelityfx-sdk/` is MIT (`LICENSE.txt`).
- Prebuilt native libraries (Turnip, libadrenotools, libc++): `licenses/PROVENANCE.md`.

## Upstream Contributors (284 deduplicated names/handles)

Contributor display names and handles are collected from upstream git commit
histories with all email addresses removed for privacy.

- 0xadb
- 1conver
- Addison Bair
- airdamien
- Alec B
- Amateurwizrd
- antiartificial
- Apollyon
- aquinas22
- AR51AurA
- Arkex-ai
- Arthur Freitas
- AzleKayn
- B16B0SS
- ballotstomper
- BED
- bibiburl
- bibigurl-yum
- Bin Meng
- BlAnK182C-bak
- blessedplummer
- BlueHeisenberg
- bluetoe
- bluetoe-99
- Blush
- breakthetargets
- Brett D
- brhode
- Bronnzy
- Bruno Baccari
- Bruno Silvestre
- Buasfe
- bubblesnout
- bulldogsajr22
- bvtterbroot
- bvtterbrot
- cashcon57
- Cassiano Martin
- Chad
- chuppatricky
- clayton06
- conongnang
- Corentin Bonjour
- corentinbonjour
- CraftyCorvid
- cuecuemoar
- d4nkn3ss
- Daazed J McFarland
- Dani
- dankman42
- Dariel Fierro
- DarkzGG
- David Sandner
- dazemc
- Desenvolvedor
- Dewey Harry D. bartolo
- Diego Pena
- donkeykong
- Douglas F
- drcrow
- duck-paradise
- Duck912
- duducs9
- DUDUYG
- Dukenheimer
- Dylan Martin
- DYNMK
- dyst
- Eduardo Barrera
- einweisen
- enum
- Erfboom
- erlo68
- EvilBoyce
- fatalis
- Felix Caceres
- Filippe Faria
- FIocker
- futondestroyer
- fuxau
- Gabriel Dias
- Gabriel Moisan Matte
- gelibeanz
- getzabelz
- Ghost
- gmourao
- GrimVisage
- Guep
- Gummi
- gustavogyn
- hardicd
- hckrman101
- Heliumrich
- Henrique Bueno
- Hookshot tester
- Hugo Claria
- HumanBean
- i-love-computers-dude
- i12bp8
- imbahzor
- Issai
- Itallo Ramon
- itaskaev2
- J
- j64esatxzdrhfg
- jabbaxipil
- jackkenney
- Jacob Cosgrave
- janvitos
- jarynclouatre
- Jason Hodge
- jcabarca
- Jeff Aigner
- Jer9
- Jiro131
- Joao Pedro Costa e Silva
- Joey Magnus
- Jordan
- Jordan Ella
- Juliann
- juliotec
- Kacper Bajenski
- kafasam
- Kareem
- kendowashere
- Kewin Lima
- klikso
- klimovich008
- Kolkka
- KrysGG
- Kurtis Hight
- Lander Gallastegi
- Laur
- Lennart Kotzur
- Leonardo Chappuis
- Leonardo Robles
- Leonidas Markodimitrakis
- lev92
- lg
- liska1304
- llun
- LNDF
- Lucas
- Lucas Lebbrecht
- lucasmazzoni45-del
- Luis
- lunar-me
- Mabec-games
- madebyjordan
- mage_92
- Maine774
- Maksim Klimovich
- Marek Vrbka
- Mathieu Sellier
- Matthew McCarty
- mayathaim-hue
- McNartin
- Mesquita
- Michael Schienbein
- midas48
- Miguel Luna
- Mihawk
- Misadique
- monsterlag
- Mooki
- Mooseca
- MustardTiger
- nachochee3e
- Nairo Martins
- nathanael.ries
- NeoLoger
- neotoxic
- Nicholas Gower
- Nick danjou
- Nicolas Hilberer
- Nitnek
- NitnekLeBorgne
- notquiteog
- NotRexed
- nullifyshot
- nyakuoff
- nyannoying
- Odran
- omgitsgela
- Oscar
- Oscar Suarez
- OscarLosu
- oscarlosu-lab
- ozwaldorf
- pablotz
- Panagiotis Athanasopoulos
- Paulo
- Pedro Flaminio
- pepe999
- Phishinabowl
- Picantes Deck
- PirateKingIsh
- pixl27
- pmwork-personal
- polackangry
- posihdun
- proci
- quazardous
- r2
- rainy
- Raulvictord
- Robin Irfan
- Robin 🐦
- RoblesLeo
- rockysscenery
- RoksTK
- russian.engineer
- Sacrappy
- SadTransGirl
- Saiyajin
- Saul Ojeda
- Segmentree
- sharkiix
- shayder
- shitping56k
- ShroomKing
- ShyVortex
- siantm
- Simon
- Simon Kim
- Simon W. Jackson
- simonwjackson
- SkippySteve
- smith
- snaildev99
- SonnikBoom
- SRhartty
- Stellarznith
- Steven Richards
- Stoom
- Sölve Svartskogen
- Taha BELLYAMANI
- test
- Tevan Carrell
- Thales Amaral
- TheCherry
- Thierre Tries
- Thomas Armstrong
- Thomas Montano
- tiktiki
- timetohitthedopeho
- Tom
- Tomas Temprano
- Tomiss
- tonesi
- Tony Malins
- ToxicToucan
- TrashPanda
- Trycky
- Tung Pham
- twisted89
- TwoToneEddy
- unixman69
- Valerio85
- valonso
- Veix
- Vicente Mediano
- Victor
- vivens12345671-netizen
- Waryxxful
- Waso
- wertredgreen
- Willian Krause
- windowsarmwrestler
- winterelfeas
- wpaif
- wyatt-poole
- xellow78-lgtm
- xenovorx
- Yanis
- Yanis MANSEUR
- yassine milal
- Yeetbot90
- YunaraDebugs
- Zacharias Xenakis
- Zhafron
- ZurielAtr
- Óscar Suárez
