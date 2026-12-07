#!/bin/bash
# reproducible extraction used for docs/rules.md
curl -sL -o virtio-v1.2-cs01.html https://docs.oasis-open.org/virtio/virtio/v1.2/cs01/virtio-v1.2-cs01.html
python3 -c "
import re,html
t=open('virtio-v1.2-cs01.html',errors='replace').read()
t=re.sub(r'<[^>]+>','',t); t=html.unescape(t); open('virtio-v1.2-cs01.txt','w').write(t)"
grep -E "^[0-9][0-9.]*[[:space:]]+Device Requirements:" virtio-v1.2-cs01.txt | sort -u
