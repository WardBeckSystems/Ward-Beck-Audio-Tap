# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# A throw-away test exchange: Asterisk from Ubuntu, run apart from this code (GPL-2.0, not linked). Eight extensions,
# 101 to 108, with test passwords. It forgets its registrations when it stops, and starts again after 5 seconds.
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends asterisk openssl && rm -rf /var/lib/apt/lists/*
# For the secure lines (106 to 108): a certificate authority of this image only. start.sh makes the exchange's
# certificate from it when the container starts, for the name exchange.test and for the container's own address. The
# tests read authority.pem out of the container and trust it.
RUN mkdir -p /etc/asterisk/keys && cd /etc/asterisk/keys \
 && openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Test exchange authority" \
      -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" -keyout authority.key -out authority.pem
COPY pjsip.conf extensions.conf /etc/asterisk/
COPY start.sh /start.sh
CMD ["sh", "/start.sh"]
