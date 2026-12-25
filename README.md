# Control My PC

Application Android et programme Windows pour piloter ses propres PC à distance, sur le même Wi-Fi ou depuis n'importe quel réseau.

## Installation

1. Sur chaque PC : lancer `ControlMyPC.exe`, cliquer sur **Installer sur ce PC**, puis **Afficher le QR code**.
2. Sur le téléphone : installer l'APK, appuyer sur **Scanner** et viser le QR code.

## Sécurité

- Chaque appareil a sa propre clé Ed25519. Les échanges sont chiffrés de bout en bout (QUIC, TLS 1.3).
- Un téléphone doit être ajouté avec un QR code affiché sur le PC : secret de 128 bits, une seule utilisation, 10 minutes, 5 essais.
- Aucun port à ouvrir sur la box. Si la liaison directe est impossible, un relais iroh transporte les données chiffrées sans pouvoir les lire.
- Le PC affiche un bandeau quand il est contrôlé, garde un journal et permet de retirer un téléphone à tout moment.
- Le service tourne sous le compte SYSTEM pour gérer l'écran de verrouillage. Le terminal s'exécute dans le compte de la personne connectée.

## Code

- `rust/core` : réseau et appairage. `rust/agent` : programme du PC. `rust/mobile` : réseau du téléphone.
- `android` : application (Kotlin, Compose).
- Chaque envoi compile et teste sur un vrai Windows et sur un Android virtuel. Les fichiers produits sont dans la branche `resultats`.
