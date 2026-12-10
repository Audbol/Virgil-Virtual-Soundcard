virgil-dante: Virgil check
==========================

This runs Virgil 0.8.8 on virgil-dante's Dante library (in place of the
Dante library Virgil ships) as a test device called "vd-virgil". It needs
about 20 minutes and Dante Controller.

1. Unzip the whole folder, then double-click run.cmd and allow administrator
   rights. If the installed Virgil is running, the window asks to stop it
   for the test. Say yes: it starts again at the end. The test keeps its own
   settings and never changes Virgil's.
   While it runs, Virgil's tray icon says Virgil is not running: don't
   start it from there until the window says it is done.

2. Follow the steps the window shows. In short:
   - vd-virgil TX 1 -> AVIOAO2 CH1: you should hear a steady low tone with a
     tick once a second. KEEP THE VOLUME LOW.
   - AVIOAI2 CH1 -> vd-virgil RX 1: if the AVIOAO2 output is cabled into
     the AVIOAI2 input, the window reports the tone coming back, and its
     delay.
   - vd-virgil TX 3 and TX 4 -> two Tesira Dante inputs, and two Tesira Dante
     outputs -> vd-virgil RX 3 and RX 4.
   - Rename one transmit and one receive channel of vd-virgil in Dante
     Controller.
   - Screenshots of the routing view and of vd-virgil's Device View help.

   Every 30 seconds the window lists what each receive channel hears:
     rx 1  -23.0 dBFS  250 Hz  tx 1 of vd_tone  click +384 frames (8.00 ms)  3/3 s steady  0 gaps
   "tx 1 of vd_tone" means the tone vd-virgil sends on TX 1 came back.
   "0 gaps" and "steady" mean the audio was clean.

3. Press Q to stop early, or wait for the end. Then send back the
   results-virgil-....zip file that the window names. Explorer opens on it.

Testing another Dante device (a RedNet, for example): route vd-virgil's
transmit channels into it, and its outputs back into vd-virgil's receive
channels. The window reports which ones come back. Steps 2 and 3 of the
window name the shop's AVIOs and Tesira, but any device works the same way.

Options (in an administrator PowerShell, in this folder):
  powershell -ExecutionPolicy Bypass -File .\virgil-check.ps1 -Minutes 30
  ... -Interface 192.168.1.50   the computer's address on the Dante network
  ... -Name vd-virgil2          another device name
  ... -NoCapture                no traffic recording

Files: virgild.exe (Virgil's daemon, built on virgil-dante), vd_tone.exe
(the test signal and listener), virgil-check.ps1 (this test), run.cmd.
