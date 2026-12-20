# An agent waiting for approval: sets its title, reports its status (OSC 7501, its message in
# base64) and waits.
printf '\033]2;Fix the login test\007'
printf '\033]7501;state=blocked:kind=permission:app=agent:msg=%s\007' "$(printf 'Run the tests?' | base64)"
sleep 4243
