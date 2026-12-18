#!/bin/bash
# greeter.sh
# Synthetic fixture for the shell token corpus checks.

program=Greeter
version=1.1
year=2026
developer=lantern-example

case $1 in
-h | --help)
	echo "$program $version"
	echo "Greetings $year $developer. For fixture use only"
	echo
	echo "Usage: greeter [options]"
	echo "Option          Long Option             Description"
	echo "-h              --help                  Show the help screen"
	echo "-n [username]   --username [username]   Specifies who to greet"
	;;
-n | --username)
	curl https://example/$2
	;;
*)
	curl https://example
	;;
esac

# Synthetic sample: a small case statement with two options, strings and variables.
