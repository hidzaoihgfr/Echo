# Écho

Un PC portable comme deuxième écran, sur le réseau de la maison.

La même application tourne sur les deux PC :
- **Ordinateur principal** : gagne un écran virtuel, capture son image, la compresse et l'envoie.
- **Deuxième écran** : la reçoit et l'affiche en plein écran.

## Première fois

1. Fermez SpaceDesk sur les deux PC.
2. Sur les deux PC, téléchargez `Echo.exe` depuis la page [Releases](https://github.com/hidzaoihgfr/echo/releases) et ouvrez-le. Si Windows affiche « Windows a protégé votre ordinateur » : « Informations complémentaires », puis « Exécuter quand même ».
3. Sur le PC fixe : « Ordinateur principal », puis « Installer ». Acceptez les demandes de Windows.
4. Sur le portable : « Deuxième écran ». Acceptez l'autorisation pour le réseau.
5. Sur le PC fixe : « Connecter », puis tapez le code affiché sur le portable.

Le portable devient un écran de plus : on y glisse ses fenêtres. Sur le portable, **I** montre les mesures et **Échap** arrête.
Sa place à gauche ou à droite se règle dans Windows : Paramètres, Système, Écran.

## Comment ça marche

| Étape | Fichier | |
|---|---|---|
| Écran virtuel | `src/win/pilote.rs`, `src/win/display.rs` | Pilote libre [Virtual Display Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver) (MIT), signé par la SignPath Foundation. Installé une fois en administrateur ; ajouté au bureau et retiré ensuite sans droits particuliers. |
| Capture | `src/win/capture.rs` | Desktop Duplication : une image seulement quand l'écran change. |
| Compression | `src/win/nvenc/` | H.264 par la puce vidéo NVIDIA, séparée de celle des jeux. Secours : compresseur de Windows, par le processeur (`src/win/soft.rs`). |
| Liaison | `src/canal.rs`, `src/decouverte.rs` | Découverte sur le réseau, puis TCP chiffré (Noise). Première fois : code à six chiffres (SPAKE2), un seul essai par code. |
| Séance | `src/seance.rs` | Trois images en vol au plus : si le réseau ralentit, l'écran est recapturé plus tard au lieu d'accumuler du retard, et le débit s'adapte. |
| Affichage | `src/win/view.rs`, `src/win/decode.rs` | Décompression par la carte graphique du portable, affichage sans file d'attente. |

Le **retard** affiché va de l'instant où Windows dessine l'image sur l'écran virtuel à celui où le portable la remet à son écran. Les deux horloges sont accordées par des allers-retours réguliers.

## Réseau

Port 47800, en UDP (découverte) et en TCP (image). Seul le portable doit autoriser Écho dans son pare-feu.

## Essais

- `cargo test` : liaison, code, découverte, adaptation au réseau. Fonctionne aussi sous Linux.
- `.github/workflows/essai.yml` : sur un vrai Windows, installe le pilote, fait discuter deux Écho et contrôle les couleurs de l'image reçue. La compression NVIDIA ne peut pas y être essayée : ces machines n'ont pas de carte graphique.

`src/win/nvenc/sys.rs` est généré depuis `nvEncodeAPI.h` (Video Codec SDK 12.1, licence MIT, pilote NVIDIA 531 ou plus récent).
