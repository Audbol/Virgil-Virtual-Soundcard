virgil-dante: Virgil check 4
============================

This runs Virgil 0.8.8 on virgil-dante's Dante library (in place of the
Dante library Virgil ships) as a test device called "vd-virgil". It needs
about 20 minutes and Dante Controller.

Check 3 played: AVIOAO2 played vd-virgil's tone with 1 ms and with 6 ms,
bit for bit. In step 3 vd-virgil stopped sending and receiving three
seconds after it started, and stayed silent: when Virgil's clock jumps to
the Dante leader's at one particular moment, our library's audio thread
went to sleep for decades. That is fixed. Step 3 now asks once more
whether you hear the tone.

1. Unzip the whole folder, then double-click run.cmd and allow administrator
   rights. If the installed Virgil is running, the window asks to stop it
   for the test. Say yes: it starts again at the end. The test keeps its own
   settings and never changes Virgil's. While it runs, Virgil's tray icon
   says Virgil is not running: don't start it from there until the window
   says it is done.

2. Follow the window. In short:
   Step 1: route vd-virgil TX 1 -> AVIOAO2-2fc3a0 CH1 (keep it if it is
     still there), press Enter, listen, answer y or n.
     KEEP THE VOLUME LOW: a low tone with a tick once a second.
     If you can, cable the AVIOAO2's output CH1 into the AVIOAI2's input
     CH1 and route AVIOAI2-61b6ac CH1 -> vd-virgil RX 1: then the window
     hears the tone too.
   Step 2: vd-virgil restarts asking receivers for 6 ms. Keep the route,
     listen again, answer y or n.
   Step 3: vd-virgil restarts as in step 1 and runs until the end. Keep
     the route, listen, answer y or n. Then rename one transmit and one
     receive channel if you like, and take screenshots. The Tesira part can
     be skipped.

   After each start the window waits up to a minute for vd-virgil to lock
   to the Dante clock. Every 30 seconds it lists what each receive channel
   hears:
     rx 1  -23.0 dBFS  250 Hz  tx 1 of vd_tone  click +384 frames (8.00 ms)  3/3 s steady  0 gaps
   "tx 1 of vd_tone" means the tone vd-virgil sends on TX 1 came back.

3. Press Q to stop, or wait for the end. Then send back the
   results-virgil-....zip file that the window names. Explorer opens on it.

Testing another Dante device (a RedNet, for example): route vd-virgil's
transmit channels into it, and its outputs back into vd-virgil's receive
channels; steps 1 and 2 work the same way with any receiver.

Options (in an administrator PowerShell, in this folder):
  powershell -ExecutionPolicy Bypass -File .\virgil-check.ps1 -Minutes 30
  ... -Interface 192.168.1.50   the computer's address on the Dante network
  ... -Name vd-virgil2          another device name
  ... -NoCapture                no traffic recording

Files: virgild.exe (Virgil's daemon, built on virgil-dante), vd_tone.exe
(the test signal and listener), virgil-check.ps1 (this test), run.cmd.
