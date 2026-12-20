# An agent that works for a while, finishes and stays open (OSC 7501).
printf '\033]7501;state=working:app=agent\007'
sleep 4
printf '\033]7501;state=done:app=agent\007'
sleep 4244
