#!/bin/bash
# Essai de l'application sur un vrai Android (émulateur) contre deux PC simulés (écrans X11).
set -x
mkdir -p captures
trap 'pkill Xvfb; pkill openbox; pkill xterm; pkill ControlMyPC' EXIT
P=com.francksalem.controlmypc
AGENT=rust/target/release/ControlMyPC
for n in 1 2; do
  Xvfb :9$n -screen 0 1600x900x24 >/dev/null 2>&1 & sleep 1
  DISPLAY=:9$n openbox >/dev/null 2>&1 & DISPLAY=:9$n xsetroot -solid "$([ $n = 1 ] && echo '#24506b' || echo '#5b3a6b')"
  DISPLAY=:9$n xterm -geometry 90x24+80+60 -fa Monospace -fs 14 -e "bash --norc" >/dev/null 2>&1 &
  DISPLAY=:9$n CMPC_DIR=/tmp/pc$n CMPC_PORT=4780$n $AGENT --serve >/dev/null 2>&1 &
done
sleep 6
adb install -r app-debug.apk
adb shell settings put global hide_error_dialogs 1
adb shell am broadcast -a android.intent.action.CLOSE_SYSTEM_DIALOGS
adb shell settings put secure immersive_mode_confirmations confirmed
adb logcat -c
MANQUE=0
shot() { adb exec-out screencap -p > captures/$1.png; }
# Appuie sur l'élément dont le texte ou la description contient $1
tap() {
  adb shell uiautomator dump /sdcard/u.xml >/dev/null; adb pull /sdcard/u.xml u.xml >/dev/null
  xy=$(python3 - "$1" <<'P'
import re,sys
s=open('u.xml',encoding='utf8').read()
for exact in (1,0):
  for m in re.finditer(r'<node [^>]*>',s):
    n=m.group(0); t=re.search(r' text="([^"]*)"',n).group(1); d=re.search(r'content-desc="([^"]*)"',n).group(1)
    if (sys.argv[1] in (t,d)) if exact else (sys.argv[1] in t or sys.argv[1] in d):
        a=list(map(int,re.search(r'bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"',n).groups())); print((a[0]+a[2])//2,(a[1]+a[3])//2); sys.exit()
P
)
  if [ -n "$xy" ]; then adb shell input tap $xy; else echo "ABSENT : $1"; MANQUE=$((MANQUE+1)); adb exec-out screencap -p > "captures/absent-$MANQUE.png"; fi
  sleep 2
}
for n in 1 2; do
  CMPC_DIR=/tmp/pc$n $AGENT --pair /tmp/code$n
  adb shell am force-stop $P
  adb shell am start -n $P/.MainActivity --es code "$(cat /tmp/code$n)"
  sleep 14
done
shot 01-accueil
tap "Voir l'écran"; sleep 6; shot 02-ecran
tap "Compris"
adb shell input swipe 1400 700 1200 500 400; sleep 1; shot 03-souris
tap "Touches spéciales"; tap "Clavier"; sleep 2; shot 04-touches
adb shell input text "echo%sBonjour_Salem"; adb shell input keyevent ENTER; sleep 2; adb shell input keyevent BACK; sleep 2; shot 04b-frappe
tap "Changer de PC"; shot 05-choix-pc
adb shell input keyevent BACK; sleep 1; tap "Quitter"; sleep 2; shot 06-pc
tap "Fichiers"; sleep 1; shot 07-fichiers; adb shell input keyevent BACK; sleep 1
tap "Terminal"; tap "Commande"; adb shell input text "ls%s/"; adb shell input keyevent ENTER; sleep 2; shot 08-terminal
adb shell input keyevent BACK; sleep 1; tap "Retour"
tap "Programmes"; sleep 3; shot 09-programmes; adb shell input keyevent BACK; sleep 1
adb shell input keyevent BACK; tap "Réglages"; shot 10-reglages
adb shell cmd uimode night yes; sleep 2; shot 11-sombre
# Version finale (code optimisé) : ajout d'un PC en collant le code, puis affichage de l'écran.
adb uninstall $P
adb install finale-debug-x86.apk
adb shell am start -n $P/.MainActivity; sleep 8
CMPC_DIR=/tmp/pc1 $AGENT --pair /tmp/code1
tap "Coller le code"; tap "Code commençant"; adb shell input text "$(cat /tmp/code1)"; sleep 2; shot 20-finale-code
tap "Ajouter"; sleep 10; shot 21-finale-accueil
tap "Voir l'écran"; sleep 6; tap "Compris"; shot 22-finale-ecran
adb logcat -d > captures/logcat.txt
cp /tmp/pc1/journal.log captures/pc1.log; cp /tmp/pc2/journal.log captures/pc2.log
grep -E "FATAL|AndroidRuntime" -A12 captures/logcat.txt | head -60
cat captures/pc1.log
grep -q "terminal ouvert" captures/pc1.log captures/pc2.log && [ $MANQUE = 0 ] && ! grep -q "FATAL EXCEPTION" captures/logcat.txt
