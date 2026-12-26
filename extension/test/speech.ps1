# Synthetic speech for the tests, made by Windows' own voice; no recording of a person.
param([string]$to)
Add-Type -AssemblyName System.Speech
$v = New-Object System.Speech.Synthesis.SpeechSynthesizer
$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$v.SetOutputToWaveFile($to, $f)
$v.Speak("Here is the page that fails. I open the settings, choose the second account, and press save. Nothing happens for about three seconds.")
$v.Speak("Then the old value comes back. I think the request is sent twice, because the counter in the corner jumps by two.")
$v.Speak("You can see it again here. If I wait a little before pressing the button, everything works as it should. So please look at the timer first.")
$v.Dispose()
