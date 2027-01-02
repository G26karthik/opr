# Try it yourself: 15 minutes

Things that cannot be tested without you: a real camera and microphone, the whole screen, and the sites you are signed in to. Nothing has to be sent to anybody. Stop where you like; every step counts by itself. Use made-up content throughout: a page, a window or a mail that could be seen by anybody.

**Install.** `chrome://extensions` → *Developer mode* on → *Load unpacked* → choose the folder `extension/src`. (Already installed from there? Press the round arrow on OPR's card, then close and open the panel.) A welcome page opens. Pin OPR (puzzle piece, then the pin).

1. **First impression (2 min).** Follow the welcome page without this list. Where did you hesitate? That is the most useful answer of all.
2. **Camera and microphone (3 min).** On any page: click OPR, switch on Camera and Mic (both must then say *On*), open *Customize camera* below Record, record a tab for 30 seconds while talking. Drag the camera, press *Full*, then *Bubble*. Watch it: are lips and voice together? Is the voice clear? How large is the file?
3. **Whole screen (2 min).** Close or cover what is private first: everything on the screen is recorded, notifications too. Choose *Screen*, record 20 seconds, scroll in another program, stop with a click on OPR's button. Is text sharp?
4. **GitHub (2 min).** Open a new issue in `opr-integration-test`, click OPR, record 10 seconds, *Put into GitHub*. A video should appear in the text box. Close the page without creating the issue.
5. **Gmail (3 min).** Open two new mails, both with nobody in *To*. Click into the text of one, click OPR, choose a recording from the list, *Put into Gmail*. It should be attached to that one only. Discard both drafts.
6. **Slack (2 min).** Only in the chat with yourself. *Put into Slack*: the video should wait above the text box. Remove it again. (Slack uploads files before you send.) Then choose a recording of some minutes, press *Put into Slack*, and change to another conversation while the bar runs: OPR should ask you where, and hand over nothing.
7. **Sleep (2 min).** Start a recording, close the lid for a minute, open it, stop. Is the recording there and playable?

8. **Cut and start over (2 min).** With the camera off, record a tab: say a sentence, wait ten seconds without touching anything, say another. Press *Cut out pauses*, then *Play*: did it cut what you would have cut? Then *Cut out a part* and drag its handles. In a second recording press *Start over* (twice).

If a page does not take the recording, OPR asks you to press the page's own attach button: does that work? If it asks which text box you mean, is it clear what to do?

9. **Draw and hide (3 min).** Never try this on real private data: if it fails, they are in the video. There is a page with an invented customer for it. In a terminal, in `extension/test/pages`: `python -m http.server 8123`, then open `http://localhost:8123/private.html`. Click OPR, *Hide parts of this page*, click the bold values, press Esc. Record the tab, scroll, press *Draw* and circle something, and press the page's own buttons: each does to the page what web applications do. Then *load the page anew*: the recorded picture should stand still, and the panel should say why. Hide something again and press Esc: it should go on. Watch the video: can a value that you hid be seen anywhere?

**Report** for each step: *worked*, or what you saw instead (a picture of the panel is enough). For steps 2 and 3 also length and size of the file.
**Remove** it afterwards on `chrome://extensions`; that deletes its recordings too.
