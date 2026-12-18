#!/bin/sh
read -r turn
pill=${turn#*'"pill":"'}
pill=${pill%%'"'*}
case $turn in *'"ready":true'*) pill="$pill ready" ;; esac
case $turn in *'"style":"brackets"'*) pill="[$pill]" ;; esac
printf '%s\n' "$pill"
