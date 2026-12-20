virgil-dante: Virgil check 6e
=============================

This runs Virgil 0.8.8 on virgil-dante's Dante library (in place of the
Dante library Virgil ships) as a test device called "vd-virgil". It needs
about 10 minutes and Dante Controller.

Check 5 played the tone in all three steps, and the tone cabled back
returned by itself after each restart. It also showed vd-virgil sending
and taking in audio in the 4 to 11 seconds before Virgil's clock had
locked to the AVIO's, which the AVIO counted as late packets. vd-virgil
now keeps its audio muted until its clock has locked, as Dante devices
do, so after each start the window waits for it to unmute. Everything
else is as in check 5.

Check 6e adds a step 4: setting vd-virgil's latency from Dante
Controller's latency menu, which now works (it stayed disabled before).

Check 6d was the same test on a newer build: vd-virgil's sending thread
now gets the Windows scheduling Virgil gives its own audio threads (it
ran at normal priority, which may be why the shop PC woke it late), and
vd-virgil has a device id of its own (it shared one with the Dante
software on the shop PC, which kept Dante Controller on that same PC from
reading it). Dante Controller may list it as a new device. Nothing to do
differently.

1. Unzip the whole folder, then double-click run.cmd and allow administrator
   rights. If the installed Virgil is running, the window asks to stop it
   for the test. Say yes: it starts again at the end. The test keeps its own
   settings and never changes Virgil's. While it runs, Virgil's tray icon
   says Virgil is not running: don't start it from there until the window
   says it is done. If the window stops with an error, it now stays open
   until you press Enter: send a screenshot or photo of the message.

2. Follow the window. In short:
   Step 1: route vd-virgil TX 1 -> AVIOAO2-2fc3a0 CH1 (keep it if it is
     still there), press Enter, listen, answer y or n.
     KEEP THE VOLUME LOW: a low tone with a tick once a second.
     If you can, cable the AVIOAO2's output CH1 into the AVIOAI2's input
     CH1 and route AVIOAI2-61b6ac CH1 -> vd-virgil RX 1: then the window
     hears the tone too.
   Step 2: vd-virgil restarts asking receivers for 6 ms. Keep the route,
     listen again, answer y or n. The tone cabled back should return to
     vd-virgil RX 1 by itself.
   Step 3: vd-virgil restarts as in step 1 and runs until the end. Keep
     the route, listen, answer y or n. Then rename one transmit and one
     receive channel if you like, and take screenshots. If the routing
     view shows a warning triangle, hover over it and take a screenshot of
     its message. The Tesira part can be skipped.

   After each start the window waits for vd-virgil to lock to the Dante
   clock and unmute (10 to 20 seconds; it gives up after a minute). Every
   30 seconds it lists what each receive channel hears:
     rx 1  -23.0 dBFS  250 Hz  tx 1 of vd_tone  click +384 frames (8.00 ms)  3/3 s steady  0 gaps
   "tx 1 of vd_tone" means the tone vd-virgil sends on TX 1 came back.

3. Press Q to stop, or wait for the end. Then send back the
   results-virgil-....zip file that the window names. Explorer opens on it.

Testing another Dante device (a RedNet, for example): route vd-virgil's
transmit channels into it, and its outputs back into vd-virgil's receive
channels; steps 1 and 2 work the same way with any receiver.

Options (in an administrator PowerShell, in this folder):
  powershell -ExecutionPolicy Bypass -File .\virgil-check.ps1 -Minutes 30
                                keeps listening 30 minutes after the last
                                step (3 by default)
  ... -Interface 192.168.1.50   the computer's address on the Dante network
  ... -Name vd-virgil2          another device name
  ... -NoCapture                no traffic recording
  ... -PtpLeader                vd-virgil leads the clock when nothing else
                                does (a network with only Dante Virtual
                                Soundcard, which can only follow)
  ... -Rate 96000               vd-virgil runs at 44100, 48000 (the
                                default), 88200 or 96000 Hz; set the
                                other devices to the same rate first

Files: virgild.exe (Virgil's daemon, built on virgil-dante), vd_tone.exe
(the test signal and listener), virgil-check.ps1 (this test), run.cmd.
