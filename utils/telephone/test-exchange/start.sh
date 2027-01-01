#!/bin/sh
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Starts the test exchange inside its container. First the exchange's certificate for its TLS (Transport Layer
# Security) port, from the authority of the image: for the name exchange.test and for the address of this container,
# so that a line that knows the exchange by either passes the check. Then Asterisk, again 5 seconds after it stops.
set -eu
cd /etc/asterisk/keys
address=$(hostname -i | cut -d' ' -f1)
openssl req -newkey rsa:2048 -nodes -subj "/CN=exchange.test" -keyout exchange.key -out exchange.request 2>/dev/null
printf 'subjectAltName=DNS:exchange.test,IP:%s\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n' "$address" > extensions
openssl x509 -req -in exchange.request -CA authority.pem -CAkey authority.key -CAcreateserial -days 30 -extfile extensions -out exchange.pem 2>/dev/null
chmod a+r exchange.key exchange.pem authority.pem
while true; do rm -f /var/lib/asterisk/astdb.sqlite3; asterisk -f; sleep 5; done
