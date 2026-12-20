# Formalys Home บน Docker Compose (0.30.0)

> For 0.31 signed updates, offline bundles and rollback, follow the [upgrade guide](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#signed-updates-031-and-later). Installing a newer kit or image does not switch the selected version. สำหรับอัปเดตผ่านเบราว์เซอร์ใน 0.32 ให้ติดตั้งชุด 0.32 แล้วให้สิทธิ์ด้วย `update-operator grant` ตามหัวข้อด้านล่างและ [browser updates](https://github.com/emu479p01/formalys/blob/master/docs/upgrades.md#browser-updates-032)

**อัปเดตผ่านเบราว์เซอร์ (0.32)**  
ติดตั้งชุดหรือ image 0.32 บนข้อมูล 0.31 เดิม เลือกเวอร์ชัน 0.32 ด้วย CLI ขณะหยุดบริการ แล้วเริ่มบริการ จากนั้นให้สิทธิ์ผู้ออกแบบในเครื่อง:

```bash
docker compose -p formalys-home exec -T formalys /opt/formalys/entrypoint.sh update-operator grant alice inventory
docker compose -p formalys-home exec -T formalys /opt/formalys/entrypoint.sh update-operator list
```

`grant` รับเฉพาะ principal ที่เป็น designer ของแอปนั้น และผูกกับ digest ของคีย์ปัจจุบัน รายการสิทธิ์เริ่มต้นว่าง ผู้ออกแบบที่ได้รับสิทธิ์ใช้แผง **Instance updates** เพื่อตรวจ ดาวน์โหลดหรืออัปโหลด แล้ว Apply หรือ Roll back ชุดนี้ยังใช้ UID เดียวกับเว็บ จึงไม่กันการรันโค้ดในเว็บ การย้อนกลับไป 0.31 ใช้ CLI ขณะหยุดบริการ ไม่ใช้เบราว์เซอร์

คู่มือนี้อ่านจบในตัวเองได้ ไม่ต้องเปิดไฟล์อื่นเพื่อเริ่มใช้งาน

ชุดนี้รัน **Formalys Home** ด้วย Docker Compose v2 บนเครื่อง Linux x86_64 ที่ใช้ Docker Engine แบบ rootful

> **สถานะ: DEV sandbox สำหรับข้อมูลสังเคราะห์เท่านั้น**
> ไม่ใช่ production hosting ไม่เชื่อมต่อ EMU ไม่มีการ deploy ไปที่ใด และไม่มีการเปิดพอร์ตให้เครือข่ายภายนอก
> อย่านำข้อมูลลูกค้า ข้อมูลจริง หรือ credential จริงมาใช้

---

## 1. ก่อนเริ่ม

| สิ่งที่ต้องมี | วิธีตรวจ |
|---|---|
| Linux x86_64 | `uname -m` ต้องได้ `x86_64` |
| Docker Engine (rootful) และ Compose v2 | `docker compose version` |
| `curl` บนเครื่องโฮสต์ (ใช้ตรวจสุขภาพและดึง CA) | `curl --version` |
| `ssh` (เฉพาะตอนเปิดจากเครื่องอื่น) | `ssh -V` |

**สิทธิ์ Docker เทียบเท่า root** ให้ใช้ `docker` เฉพาะผู้ดูแลที่ไว้ใจได้

ชุดนี้ไม่ต้องติดตั้ง Rust, Node หรือไลบรารีเพิ่มเติม และไม่แก้ไขไฟล์ระบบ เช่น `/etc/hosts` หรือ trust store

---

## 2. เริ่มใช้งานอย่างรวดเร็ว

ทุกคำสั่งในคู่มือนี้ต้องใส่ `-p formalys-home` เสมอ (เหตุผลอยู่ในหัวข้อ 3) ค่านี้ใช้กับ instance `home` เท่านั้น ถ้าเป็น instance อื่นให้ใช้ `-p formalys-<instance>` หรือไม่ใส่ `-p` เลยแล้วรันจากในโฟลเดอร์ชุดนั้น (ดูหัวข้อ 5B) ห้ามใช้ `-p formalys-home` กับชุดของ instance อื่น เพราะจะไปสร้าง container ของ `home` ใหม่ด้วยค่าของชุดนั้น

**2.1 เข้าโฟลเดอร์ชุดติดตั้งและเริ่มบริการ**

```bash
sha256sum -c formalys-compose-0.30.0-linux-x86_64.tar.gz.sha256
tar -xzf formalys-compose-0.30.0-linux-x86_64.tar.gz
cd formalys-compose-0.30.0-linux-x86_64
cp .env.example .env    # ไม่บังคับ ถ้าไม่สร้าง .env จะใช้ค่าเริ่มต้น (หัวข้อ 5A)
docker compose -p formalys-home up -d --build --wait
```

คำสั่งนี้ build image, สร้าง volume เก็บข้อมูลถ้ายังไม่มี, รัน `./formalys-home init` (ทำซ้ำได้ ไม่เขียนทับข้อมูลเดิม) แล้วเริ่ม `formalys-web` และรอจนตรวจสุขภาพผ่าน

**2.2 ดึง designer key**

```bash
docker compose -p formalys-home exec -T formalys ./formalys-home key
```

คำสั่งจะพิมพ์ key ออกทางจอ ให้คัดลอกไปเก็บในที่ปลอดภัย (เช่น password manager) **อย่าวางใน chat, ticket หรือไฟล์ที่ซิงก์** และอย่าเขียนลง shell history ที่ใช้ร่วมกัน

**2.3 ดึง CA สาธารณะ**

```bash
docker compose -p formalys-home exec -T formalys cat /data/home/tls/ca.crt > ca.crt
```

ไฟล์ `ca.crt` เป็นใบรับรองสาธารณะเท่านั้น ไม่มี private key

**2.4 ตรวจสุขภาพแบบ verified HTTPS**

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert ./ca.crt \
  https://formalys.test:18443/api/context
```

ผลที่ถูกต้องคือ

```json
{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}
```

ถ้าตั้ง origin อื่นใน `.env` (หัวข้อ 5A) ให้ใช้ชื่อและพอร์ตนั้นแทนในคำสั่งนี้ทุกจุด ถ้าไม่ผ่าน ให้ดูหัวข้อ 10 ห้ามใช้ `curl -k` หรือ `--insecure` เพื่อข้ามการตรวจใบรับรอง

**2.5 เปิดในเบราว์เซอร์ (บนเครื่องโฮสต์เอง)**

1. เพิ่มบรรทัดนี้ในไฟล์ hosts ของเครื่องที่เปิดเบราว์เซอร์:
   ```text
   127.0.0.1 formalys.test
   ```
2. สร้าง browser profile สำหรับทดสอบแยกต่างหาก
3. นำเข้า **เฉพาะ** `ca.crt` เข้า profile นั้น
4. เปิด `https://formalys.test:18443` แล้วลงชื่อเข้าใช้ด้วย key จากข้อ 2.2

---

## 3. ทำไมต้องคงชื่อ project ไว้

Compose ตั้งชื่อ project จากชื่อโฟลเดอร์ถ้าไม่ระบุเอง และใช้ชื่อนั้นตั้งชื่อ volume เช่น `<project>_state`

- บริการนี้เก็บฐานข้อมูล key รหัส TLS และ backup ไว้ใน named volume ชื่อ **`formalys-home_state`** (ชื่อ project `formalys-home` ต่อด้วยชื่อ volume `state` ใน `compose.yaml`)
- ชื่อ project คือ `formalys-<FORMALYS_INSTANCE>` (ค่าเริ่มต้น `formalys-home`) ตั้ง `FORMALYS_PROJECT` ใน `.env` ได้ถ้าต้องการชื่ออื่น ถ้าเปลี่ยนชื่อโฟลเดอร์ เปลี่ยน `FORMALYS_PROJECT` หรือรันด้วย `-p` ที่ไม่ตรงกับค่าเดิม Compose อาจสร้าง volume ชื่อใหม่ที่ว่างเปล่า ทำให้ดูเหมือนข้อมูลหาย ทั้งที่ข้อมูลเดิมยังอยู่ใน volume เก่า
- `-p formalys-home` ยังใช้ได้กับ instance เดียวที่ใช้ค่าเริ่มต้น และทำให้ชื่อ volume คงที่ทุกครั้งที่รัน รวมถึงหลังอัปเกรดชุดติดตั้ง
- ถ้ามีหลาย instance บนเครื่องเดียว ตั้ง `FORMALYS_INSTANCE` ไม่ซ้ำกัน แต่ละชุดจะได้ project และ volume ของตัวเองโดยอัตโนมัติ ดูหัวข้อ 5B

ตรวจชื่อ volume ได้ด้วย

```bash
docker volume ls | grep formalys-home
```

ถ้ารายการไม่ตรงกับ `formalys-home_state` ให้หยุดและตรวจก่อนทำอย่างอื่น

---

## 4. คำสั่งประจำวัน

ทุกคำสั่งเริ่มด้วย `docker compose -p formalys-home` (สำหรับ instance อื่นใช้ `-p formalys-<instance>`)

| งาน | คำสั่ง | หมายเหตุ |
|---|---|---|
| เริ่มหรือ build ใหม่ | `up -d --build --wait` | รัน `init` แบบทำซ้ำได้ ไม่เขียนทับข้อมูล |
| เริ่มอีกครั้งหลังหยุด | `start` หรือ `up -d --wait` | ใช้หลังรีบูตเครื่องด้วย ถ้าคอนเทนเนอร์ไม่ขึ้นเอง |
| ดูสถานะ | `ps` | ตรวจสถานะ health ของบริการ `formalys` |
| ดู log | `logs --tail=100 formalys` | ห้ามวาง log ที่มี key หรือ token ลง chat |
| หยุดชั่วคราว | `stop` | volume ยังอยู่ครบ |
| ลบคอนเทนเนอร์ | `down` | volume ยังอยู่ ใช้ได้ตามปกติ |
| พิมพ์ key | `exec -T formalys ./formalys-home key` | ดูข้อ 2.2 |
| ดึง CA | `exec -T formalys cat /data/home/tls/ca.crt` | ดูข้อ 2.3 |
| ย้าย origin (ขณะหยุด) | `run --rm --no-deps formalys move-origin <NEW>` | ดูหัวข้อ 5A.4 |
| เริ่ม tunnel (ไม่บังคับ) | `--profile tunnel up -d --wait` | ดูหัวข้อ 5A.3 |
| ตรวจสอบ backup (ขณะหยุด) | `run --rm --no-deps formalys verify-backup <NAME>` | ดูหัวข้อ 8 (ต้องหยุด `formalys` ก่อน) |
| เตรียมไฟล์กู้คืน (ขณะหยุด) | `run --rm --no-deps formalys recover <NAME>` | ดูหัวข้อ 8 (ไม่สลับใช้งานอัตโนมัติ) |

**ห้ามใช้ `down -v`** คำสั่งนี้ลบ volume ทั้งหมด รวมฐานข้อมูล key รหัส TLS และ backup ที่เก็บไว้ในนั้น ไม่มีทางกู้คืน

---

## 5. การเข้าถึงจากเครื่องอื่นผ่าน SSH

ค่าเริ่มต้นฟังที่ loopback ของโฮสต์ (`127.0.0.1:18443`) จึงต้องใช้ SSH tunnel วิธีเดียวกับชุด native ทุกประการ (ถ้าต้องการ origin สาธารณะ ดูหัวข้อ 5A)

**บนเครื่องโฮสต์** ไม่ต้องทำอะไรเพิ่ม บริการฟังอยู่แล้ว

**บนเครื่องลูกข่าย** เปิด tunnel:

```bash
ssh -L 127.0.0.1:18443:127.0.0.1:18443 USER@SERVER
```

แล้วทำดังนี้

1. เพิ่มในไฟล์ hosts ของเครื่องลูกข่าย:
   ```text
   127.0.0.1 formalys.test
   ```
2. คัดลอก **เฉพาะ** `ca.crt` จากข้อ 2.3 มายังเครื่องลูกข่าย ห้ามคัดลอก key ใด ๆ
3. สร้าง browser profile สำหรับทดสอบแยก แล้วนำเข้าเฉพาะ `ca.crt` ไปยัง profile นั้น
4. ตรวจผ่าน tunnel ด้วยคำสั่งนี้ (ตั้งค่า `--cacert` ให้ชี้ไปยังไฟล์ที่คัดลอกมา):
   ```bash
   curl --resolve formalys.test:18443:127.0.0.1 \
     --noproxy '*' \
     --cacert ./ca.crt \
     https://formalys.test:18443/api/context
   ```
5. เปิด `https://formalys.test:18443` ใน profile ที่ทดสอบไว้

ห้ามเปิดพอร์ต 18443 ให้เครือข่ายภายนอก ห้ามตั้ง port forward เพิ่มเติม การเข้าถึงจากอินเทอร์เน็ตทำได้ตามหัวข้อ 5A เท่านั้น

---

## 5A. ตั้งค่า origin, โหมด proxy และ Cloudflare Tunnel (0.29.0)

ค่าเริ่มต้นยังเป็น `https://formalys.test:18443` บน loopback ของโฮสต์ หากต้องการชื่อสาธารณะ เช่น `forms.example.com` ให้ตั้งค่าใน `.env` **ก่อนเริ่มบริการครั้งแรก** และดูวิธีย้ายหลังจากนั้นในข้อ 5A.4

> **สถานะ: ยังเป็น DEV sandbox** ใครก็ตามที่เข้าถึง URL จะเห็นหน้าลงชื่อเข้าใช้ ควรใส่ Cloudflare Access หรือ Tailscale ACL ไว้หน้าเสมอ และยังใช้ได้กับข้อมูลสังเคราะห์เท่านั้น

**5A.1 ไฟล์ `.env`**

```bash
cp .env.example .env
```

| ตัวแปร | ค่าเริ่มต้น | ความหมาย |
|---|---|---|
| `FORMALYS_PROJECT` | `formalys-<FORMALYS_INSTANCE>` (ปิดไว้ใน `.env.example`) | ชื่อ Compose project ซึ่งขึ้นต้นชื่อ volume (`<ชื่อ>_state`) ตั้งเฉพาะเมื่อต้องการชื่ออื่น ชุดติดตั้งแต่ละชุดบนเครื่องเดียวกันต้องมีชื่อไม่ซ้ำกัน |
| `FORMALYS_TUNNEL_METRICS_PORT` | `20241` | พอร์ต metrics ของ `cloudflared` บน loopback ถ้ามีหลาย instance ที่รัน tunnel ของตัวเอง ต้องตั้งให้ไม่ซ้ำกัน |
| `FORMALYS_INSTANCE` | `home` | ชื่อ instance ใช้ 1–48 ตัวอักษร ขึ้นต้นด้วย a–z ตามด้วย a–z 0–9 `_` หรือ `-` บันทึกตอนเริ่มครั้งแรกและเปลี่ยนภายหลังไม่ได้ |
| `FORMALYS_ENV` | `DEV` | `DEV`, `UAT` หรือ `PROD` บันทึกตอนเริ่มครั้งแรกและเปลี่ยนภายหลังไม่ได้ |
| `FORMALYS_ORIGIN` | `https://formalys.test:18443` | `https://HOST` หรือ `https://HOST:PORT` ชื่อ DNS ตัวพิมพ์เล็กอย่างน้อยสองส่วน (TLD ใดก็ได้) พอร์ต 443 ไม่รับ ให้เขียนแบบไม่มีพอร์ตแทน ไม่รับ IP address และไม่รับส่วนท้ายสุดที่เป็นตัวเลขล้วน |
| `FORMALYS_MODE` | `tls` | `tls` ให้บริการ HTTPS ด้วยใบรับรองของ Home, `proxy` ให้บริการ HTTP ธรรมดาสำหรับ reverse proxy บนเครื่องเดียวกัน |
| `FORMALYS_LISTEN` | `127.0.0.1:18443` | `ADDR:PORT` พอร์ต 1024 ขึ้นไป ต้องระบุเมื่อ origin ไม่มีพอร์ตหรือพอร์ตต่ำกว่า 1024 โหมด `proxy` รับเฉพาะ loopback |
| `TUNNEL_TOKEN` | placeholder | โทเคนของ Cloudflare Tunnel ใช้เฉพาะ profile `tunnel` **เป็นความลับ ห้าม commit `.env` และห้ามใส่โทเคนจริงในไฟล์ `.env.example`** |

ค่าเหล่านี้ รวมทั้ง `FORMALYS_INSTANCE` และ `FORMALYS_ENV` ถูกอ่านและบันทึกไว้ในข้อมูลของ Home ตอนเริ่มครั้งแรก หลังจากนั้นบริการใช้ค่าที่บันทึกไว้ ถ้าค่าใน `.env` ไม่ตรงกับที่บันทึกไว้ บริการจะไม่เริ่มและแจ้งข้อผิดพลาด ในเวอร์ชันนี้ยังไม่มีคำสั่งเปลี่ยนโหมดหรือ listen บนข้อมูลที่มีอยู่แล้ว

**5A.2 โหมด proxy**

ตั้ง `FORMALYS_MODE=proxy` และ `FORMALYS_LISTEN=127.0.0.1:18080` แล้วเริ่มบริการตามปกติ Formalys จะรัน `serve-proxy` และตรวจสุขภาพด้วย HTTP ธรรมดาไปยัง listen address โดยส่ง `Host` เป็นชื่อ origin ฝั่ง proxy ต้องส่ง `Host` เดิมต่อไปและให้เบราว์เซอร์เข้าถึงผ่าน HTTPS Formalys ไม่เชื่อ header `X-Forwarded-*`

**5A.3 Cloudflare Tunnel (ไม่บังคับ)**

1. ใน Cloudflare Zero Trust สร้าง tunnel และเพิ่ม public hostname: `forms.example.com` ไปยัง service `http://127.0.0.1:18080`
2. ตั้ง `FORMALYS_ORIGIN=https://forms.example.com`, `FORMALYS_MODE=proxy`, `FORMALYS_LISTEN=127.0.0.1:18080` และใส่ `TUNNEL_TOKEN` ใน `.env` (ค่าจริงห้าม commit)
3. เริ่มบริการพร้อม tunnel:
   ```bash
   docker compose -p formalys-home --profile tunnel up -d --wait
   ```
   คอนเทนเนอร์ `cloudflared` ใช้ image `cloudflare/cloudflared:2026.12.2` แบบ host network จึงเข้าถึง `127.0.0.1:18080` ได้ และไม่มีการเปิดพอร์ตขาเข้า
4. **แนะนำให้ตั้ง Cloudflare Access** สำหรับ `forms.example.com` และอนุญาตเฉพาะผู้ใช้ที่ต้องการ
5. ทดสอบ:
   ```bash
   curl -sS -H 'Host: forms.example.com' http://127.0.0.1:18080/api/context
   curl -sS https://forms.example.com/api/context
   ```
   ผลที่ถูกต้องคือ `{"env":"DEV","instance":"home","origin":"https://forms.example.com"}`

การใช้ Tailscale Serve หรือ Caddy และขั้นตอนย้าย origin แบบ offline อยู่ใน [docs/public-access.md](../../docs/public-access.md) ซึ่งเป็นภาษาอังกฤษ

**5A.4 ย้าย origin ของข้อมูลที่มีอยู่ (`move-origin`)**

คำสั่งนี้เปลี่ยน origin ที่บันทึกไว้เมื่อบริการหยุดอยู่เท่านั้น จะเพิกถอน session ทั้งหมด แต่คีย์เข้าใช้งานยังใช้ได้ โหมดและ listen ไม่เปลี่ยน ถ้าชื่อโฮสต์เปลี่ยนในโหมด `tls` ระบบจะสร้าง CA และใบรับรองใหม่ ต้องดึง `ca.crt` ใหม่ตามหัวข้อ 2.3 backup ที่สร้างก่อนย้ายยังมี origin เดิม `verify-backup` และ `recover` ยังรับได้และแสดงหมายเหตุ สำเนาที่กู้คืนต้องรัน `formalys-web origin-move` ก่อนนำไปใช้

1. หยุดบริการและสำรองข้อมูล:
   ```bash
   docker compose -p formalys-home stop formalys
   docker compose -p formalys-home run --rm --no-deps formalys backup
   ```
2. แก้ `.env` เป็น `FORMALYS_ORIGIN=https://forms.example.com` (แก้ก่อนหรือหลังคำสั่งย้ายก็ได้) แล้วรันคำสั่งย้าย:
   ```bash
   docker compose -p formalys-home run --rm --no-deps formalys move-origin https://forms.example.com
   ```
3. เริ่มบริการ:
   ```bash
   docker compose -p formalys-home up -d --wait
   ```
4. ถ้าโหมดเป็น `tls` และชื่อเปลี่ยน ให้ดึง `ca.crt` ใหม่ตามหัวข้อ 2.3 แล้วทดสอบตามหัวข้อ 2.4 ด้วย origin ใหม่

ระหว่างย้าย `FORMALYS_ORIGIN` จะเป็น origin เดิมหรือ origin ใหม่ก็ได้ แต่ก่อน `up` ครั้งถัดไปต้องเป็น origin ใหม่ ไม่อย่างนั้นการเริ่มจะถูกปฏิเสธ ให้แก้ `.env` แล้วลองใหม่

healthcheck ของ Compose เรียก `entrypoint.sh health` ซึ่งใช้ได้ทั้งโหมด `tls` และ `proxy` และ `cloudflared` เปิด metrics ไว้ที่ `127.0.0.1:${FORMALYS_TUNNEL_METRICS_PORT}` (ค่าเริ่มต้น `20241`) เท่านั้น

---

## 5B. หลาย instance บนเครื่องเดียว (0.30.0)

เครื่องเดียวรันได้หลาย instance เช่น DEV, UAT และ PROD แต่ละ instance มี origin พอร์ต listen ข้อมูล key backup และ tunnel ของตัวเอง

- ทำสำเนาโฟลเดอร์ชุดติดตั้งหนึ่งชุดต่อหนึ่ง instance ในแต่ละชุดให้มี `.env` ของตัวเอง โดยตั้ง `FORMALYS_INSTANCE`, `FORMALYS_ENV`, `FORMALYS_ORIGIN`, `FORMALYS_MODE`, `FORMALYS_LISTEN` และ (ถ้ารัน tunnel ของตัวเอง) `FORMALYS_TUNNEL_METRICS_PORT` ให้ไม่ซ้ำกับชุดอื่น
- `FORMALYS_INSTANCE` และ `FORMALYS_ENV` ต้องมีใน `.env` ทุกชุด เพราะ Compose ส่งค่าเหล่านี้เข้าคอนเทนเนอร์เสมอ
- ชุด Compose ใช้ host network ดังนั้นแต่ละชุดต้องมีพอร์ต `FORMALYS_LISTEN` ของตัวเอง
- ใช้ `TUNNEL_TOKEN` แยกต่อ instance หรือใช้ `cloudflared` ตัวเดียวที่มี ingress rule หลายข้อ
- ขั้นตอน ตัวอย่างคำสั่ง การตรวจสอบ และรายการตรวจก่อนใช้งานอยู่ใน [docs/public-access.md](../../docs/public-access.md#several-instances-on-one-server-0300)

## 6. ใบรับรอง CA และ TLS

- ตอน `init` ระบบสร้าง CA ชั่วคราว เซ็นใบรับรองเซิร์ฟเวอร์สำหรับ `formalys.test` แล้ว **ลบ private key ของ CA ทิ้ง**
- ที่เก็บถาวรมีเพียง `ca.crt` (สาธารณะ) และ `server.crt` / `server.key` (ของเซิร์ฟเวอร์ ทั้งสองอยู่ใน volume ภายใต้ `/data/home/tls/`)
- `server.key` เป็นความลับ ห้ามคัดลอกออกจากคอนเทนเนอร์หรือ volume และห้ามนำไปไว้ในอิมเมจหรือ git
- เครื่องที่จะเชื่อถือบริการนี้ต้องนำเข้าเฉพาะ `ca.crt` เข้า browser profile ทดสอบเท่านั้น ห้ามนำเข้าไฟล์อื่น
- ระบบไม่ออกใบรับรองใหม่ให้อัตโนมัติ เมื่อใบรับรองเซิร์ฟเวอร์หมดอายุ ผู้ดูแลต้องตัดสินใจเองว่าจะเริ่ม instance ใหม่ด้วย volume ใหม่หรือไม่ (ดูข้อจำกัดในหัวข้อ 11)
- ถ้า `move-origin` เปลี่ยนชื่อโฮสต์ในโหมด `tls` ระบบจะสร้าง CA และใบรับรองใหม่ ต้องดึง `ca.crt` ใหม่และนำเข้า profile ทดสอบอีกครั้ง
- ห้ามปิดการตรวจใบรับรองทุกกรณี ไม่ว่าจะใช้ `curl -k`, `--insecure` หรือสวิตช์ของเบราว์เซอร์

---

## 7. Backup

Backup ต้องทำขณะบริการหยุดเท่านั้น เพื่อให้ไฟล์ฐานข้อมูลสอดคล้องกัน คำสั่ง backup จะปฏิเสธการทำงานถ้าเซิร์ฟเวอร์ยังทำงานอยู่

**7.1 หยุดบริการ**

```bash
docker compose -p formalys-home stop formalys
```

**7.2 สร้าง backup**

```bash
docker compose -p formalys-home run --rm --no-deps formalys backup
```

ผลลัพธ์จะพิมพ์บรรทัด `backup: <path>` โดย path อยู่ภายใน volume ใต้ `/data/home/backups/formalys-<เวลา UTC>` ซึ่งเป็นรูปแบบเดียวกับชุด native (พฤติกรรมของคำสั่ง `backup` ไม่เปลี่ยนใน 0.7.0) หากต้องการตรวจสอบหรือเตรียมไฟล์กู้คืนจาก backup นี้ ให้ดูหัวข้อ 8 (หมายเหตุ: `verify-backup` และ `recover` รับเฉพาะ backup แบบไฟล์เดี่ยวที่ไม่มีไฟล์ sidecar เช่น `-wal`, `-shm`, `-journal` และต้องมี schema ตรงกับ `formalys-web` ที่ใช้งานอยู่ คือ schema 9 สำหรับ 0.19, schema 8 สำหรับ 0.18, schema 7 สำหรับ 0.17 และ schema 6 สำหรับ 0.13 ถึง 0.16)

**7.3 เริ่มบริการกลับ**

```bash
docker compose -p formalys-home up -d --wait
```

**7.4 คัดลอก backup ออกจาก volume (แนะนำ)**

Backup ที่อยู่แค่ใน volume เดียวกันจะหายไปพร้อมกับ volume จึงควรคัดลอกไปเก็บนอกเครื่องหรือบนดิสก์อื่น

```bash
umask 077
mkdir ./offhost-backup
docker compose -p formalys-home cp formalys:/data/home/backups/. ./offhost-backup/
```

ย้ายสำเนาไปเก็บนอกเครื่องในที่ปลอดภัย คำสั่งนี้ยังไม่ได้ทดสอบกับ Docker Engine จริง

สำเนานี้มีเฉพาะฐานข้อมูลและไฟล์ประกอบของ SQLite ไม่มีใบรับรองหรือไฟล์คีย์ หากต้องการกู้ทั้งระบบ ให้หยุดบริการและเก็บสำเนา `/data/home` ทั้งชุดแยกไว้แบบเข้ารหัส ห้ามส่งคีย์ผ่านแชตหรือเก็บใน Git

**ข้อควรระวัง**

- ไฟล์ backup มีฐานข้อมูลและอาจมี key หรือ metadata ที่ละเอียดอ่อน จัดเก็บแบบจำกัดสิทธิ์ (`0600` / `0700`) และห้ามนำเข้า git
- ควรทำ backup ก่อนอัปเกรดทุกครั้ง และก่อนลบหรือย้ายบริการ
- ไม่มีการ backup อัตโนมัติ ผู้ดูแลต้องกำหนดรอบเอง

---

## 8. ตรวจสอบ backup, เตรียมไฟล์กู้คืน (0.7.0) และ Restore / Rollback

ตั้งแต่เวอร์ชัน **0.7.0** entrypoint ของ Compose ส่งต่อคำสั่ง `verify-backup <NAME>` และ `recover <NAME>` ไปยัง `./formalys-home` เพื่อตรวจและเตรียมไฟล์ฐานข้อมูลแบบ offline จาก **backup ที่เชื่อถือได้ซึ่งสร้างขณะบริการหยุดแล้ว (trusted stopped backup)** ของข้อมูลสังเคราะห์ใน state ส่วนตัวเท่านั้น

### 8.1 เงื่อนไขและรูปแบบชื่อ backup

- ต้องเป็น Home ที่ `init` ไว้แล้ว และ**หยุดบริการอยู่เท่านั้น** คำสั่งจะถือ lock ของ launcher และปฏิเสธหากเซิร์ฟเวอร์ยังทำงานอยู่ มี PID ที่ยังทำงาน หรือพอร์ต listen ที่บันทึกไว้ (ค่าเริ่มต้น `127.0.0.1:18443`) ยังถูกใช้งาน
- `<NAME>` ต้องเป็น**ชื่อโฟลเดอร์ basename เท่านั้น** ใต้ `/data/home/backups/` ตามรูปแบบ `formalys-YYYYMMDDTHHMMSSZ` (อาจมี `-<ตัวเลข>` ต่อท้าย เช่น `formalys-20261219T060000Z` หรือ `formalys-20261219T060000Z-12345`) ระบบปฏิเสธ path ที่มี `/`, `..` หรือ symlink

```bash
docker compose -p formalys-home stop formalys
docker compose -p formalys-home run --rm --no-deps formalys verify-backup formalys-20261219T060000Z
docker compose -p formalys-home run --rm --no-deps formalys recover formalys-20261219T060000Z
```

### 8.2 การทำงานของ `verify-backup <NAME>` และ `recover <NAME>`

- **`verify-backup <NAME>`**: ตรวจเฉพาะไฟล์ `/data/home/backups/<NAME>/formalys.db` โดยคัดลอกไปตรวจในไฟล์ชั่วคราวส่วนตัวด้วย Python 3 stdlib (`sqlite3`) และปฏิเสธหากพบ symlink, ไฟล์ไม่ปกติ, ไฟล์แปลกปลอม, ไฟล์ sidecar ของ SQLite (`-wal`, `-shm`, `-journal`), ฐานข้อมูลเสียหาย (`integrity_check` / `foreign_key_check` ไม่ผ่าน), schema ไม่ตรงกับ `formalys-web` ที่ใช้งานอยู่ (ใช้ schema 9 สำหรับ 0.19, schema 8 สำหรับ 0.18, schema 7 สำหรับ 0.17 และ schema 6 สำหรับ 0.13 ถึง 0.16) หรือตารางไม่ครบ (`web_identity`, `forms`, `principals`, `sessions`, `events`, `records`, `catalogs`, `import_previews`, `form_history` และ `saved_views` ใน schema 6), ฟอร์มปัจจุบันไม่สอดคล้องกับ `form_history`, ตัวตน Home ไม่ตรง (`home`, `DEV` และ origin ที่บันทึกไว้ ค่าเริ่มต้นคือ `https://formalys.test:18443`) หรือ digest ของคีย์ `alice` (`designer`, `inventory`) ไม่ตรงกับ**คีย์ปัจจุบัน** (`/data/home/alice-designer.key`)
  - **ไม่แก้ไข**ไฟล์ backup ต้นทางและไม่แก้ไขฐานข้อมูลที่ใช้งานอยู่ และไม่พิมพ์ความลับหรือข้อมูลดิบจากฐานข้อมูลลง log
- **`recover <NAME>`**: รันการตรวจทั้งหมดเหมือน `verify-backup <NAME>` แล้วสร้างไฟล์ฐานข้อมูลใหม่ที่ทำความสะอาดแล้ว**เฉพาะที่** `/data/home/recovered/<NAME>/formalys.db` (สิทธิ์ `0600` ภายในไดเรกทอรีส่วนตัว `0700`)
  - **ไม่เขียนทับ**: ปฏิเสธหาก `/data/home/recovered/<NAME>` มีอยู่แล้ว
  - **ล้างข้อมูลชั่วคราวในสำเนาที่กู้คืนเท่านั้น**: ล้างตาราง `sessions`, `import_previews` และ `change_previews` เพื่อป้องกันการนำเซสชันหรือ preview ที่ค้างอยู่กลับมาใช้
  - **คงข้อมูลหลักไว้**: เก็บ `records`, `events`, สิทธิ์/บทบาท (`principals` และ grants), `forms`, `catalogs`, `form_history` และ `saved_views` ตามสภาพ ณ เวลาที่ทำ backup
  - **ไม่แก้ไข** backup ต้นทางและไม่แตะฐานข้อมูลจริง และ**ไม่สลับมาใช้งานอัตโนมัติ (no automatic activation)**

### 8.3 ความเสี่ยงจากสิทธิ์ที่ถูกย้อนกลับและข้อจำกัดสำคัญ

- **ความเสี่ยงจากบทบาทและสิทธิ์ที่ถูกย้อนกลับ (Restored roles & grants risks)**: เนื่องจากไฟล์ที่กู้คืนคงตาราง `principals` (บทบาท `role`, สิทธิ์ `app_admin`, สิทธิ์ `editor` ของ viewer และ key digest) ตามเวลาที่ทำ backup หากนำไฟล์ที่กู้คืนมาสลับใช้งานจริง **คีย์ผู้ใช้ สิทธิ์ app-admin หรือสิทธิ์แก้ไขข้อมูลของ viewer ที่ถูกเพิกถอน ลดสิทธิ์ หรือหมุนเวียนไปหลังเวลา backup จะกลับมามีผลอีกครั้ง** แม้ `sessions` และ `import_previews` จะถูกล้างแล้ว (บังคับให้ลงชื่อเข้าใช้ใหม่และ preview ใหม่) แต่คีย์เดิมที่ยังอยู่ใน backup จะลงชื่อเข้าใช้ได้อีกทันทีหลังเปิดใช้งาน ผู้ดูแลจึงต้องตรวจสอบรายชื่อผู้ใช้และสิทธิ์ทันทีหลังเปิดใช้งาน และเพิกถอนหรือออกคีย์ใหม่ตามความจำเป็น
- **ต้องตรงกับคีย์ปัจจุบัน**: ทั้งสองคำสั่งตรวจเทียบกับ `/data/home/alice-designer.key` ปัจจุบัน backup จาก volume/instance อื่น จากก่อนสร้าง state ใหม่ หรือจากก่อนเปลี่ยนคีย์ `alice` จะถูกปฏิเสธ
- **รับเฉพาะ trusted stopped backup แบบสะอาด**: ใช้ได้กับ backup ส่วนตัวที่สร้างขณะหยุดของข้อมูลสังเคราะห์เท่านั้น ห้ามใช้กับไฟล์ SQLite จากแหล่งที่ไม่น่าเชื่อถือ ไม่รองรับ hot backup, backup ที่ schema ไม่ตรงกับ `formalys-web` ที่ใช้งานอยู่ หรือ backup ที่มีไฟล์ sidecar (`-wal`, `-shm`, `-journal`)
- **backup schema 5 กับชุด 0.13 และ 0.14**: ชุด 0.13 และ 0.14 ไม่รับ backup ที่เป็น schema 5 และจะแจ้ง `database is not schema version 6` ให้เลือกทำอย่างใดอย่างหนึ่ง (ก) ใช้ชุด 0.12 รันคำสั่ง `verify-backup` และ `recover` กับ backup นั้น แล้วสลับใช้ไฟล์ที่กู้คืนตามหัวข้อ 8.4 และตรวจสิทธิ์ตามหัวข้อ 8.3 จากนั้นจึงเริ่มบริการด้วย 0.13 หรือ 0.14 ซึ่งจะอัปเกรดเป็น schema 6 หรือ (ข) หยุดบริการ สร้าง backup ใหม่ด้วยคำสั่ง `backup` แล้วเริ่มบริการด้วย 0.13 หรือ 0.14 บนฐานข้อมูลเดิมโดยตรง ซึ่งจะอัปเกรดเป็น schema 6 ตอนเปิดครั้งแรก
- **กู้คืนเฉพาะฐานข้อมูล**: ไม่ตรวจและไม่กู้คืนไฟล์ใบรับรอง TLS (`tls/ca.crt`, `tls/server.crt`, `tls/server.key`) หรือไฟล์คีย์ `alice-designer.key`

### 8.4 การสลับใช้งานด้วยตนเอง (Manual activation) และ Rollback

ใช้เมื่อผู้ดูแลตัดสินใจเปิดใช้งานไฟล์จาก `/data/home/recovered/<NAME>/formalys.db` หรือต้องย้อนข้อมูลกลับ/ย้อนเวอร์ชัน การสลับไฟล์จะทับข้อมูลปัจจุบันทั้งหมดที่บันทึกไว้หลัง backup

1. หยุดบริการ: `docker compose -p formalys-home stop formalys`
2. เก็บสำเนาสถานะปัจจุบันทั้งชุดก่อนกู้ วิธีนี้ใช้กับ volume เดิมที่ยังมีคีย์และใบรับรองตรงกับฐานข้อมูลเท่านั้น
3. ใช้บัญชีเจ้าของข้อมูล UID/GID 10001 ย้ายไฟล์ `formalys.db` รวมถึงไฟล์ `-wal`, `-shm`, `-journal` ที่มีอยู่ออกจาก `/data/home` ไปเก็บในไดเรกทอรีสำรองใหม่ จากนั้นคัดลอกไฟล์ที่กู้คืน `/data/home/recovered/<NAME>/formalys.db` (หรือไฟล์จาก backup ชุดเดียวกันในกรณี rollback ไปเวอร์ชันก่อนหน้า) มาวางเป็น `/data/home/formalys.db` ตั้งสิทธิ์ไฟล์เป็น `0600` และตรวจเจ้าของก่อนเปิดบริการ ห้ามผสมไฟล์ sidecar จากฐานข้อมูลเดิมกับไฟล์ที่กู้คืน
4. ถ้าต้อง rollback เวอร์ชัน ให้นำ package เวอร์ชันเก่ากลับมาและ build ใหม่ (ดูหัวข้อ 9) **ห้ามเปิดฐานข้อมูลที่เวอร์ชันใหม่เปิดแล้วด้วยเวอร์ชันเก่า** ต้อง restore backup ก่อนเสมอ
5. เริ่มบริการ: `docker compose -p formalys-home up -d --build --wait` แล้วตรวจด้วยข้อ 2.4 จากนั้นตรวจสอบบทบาท สิทธิ์ และคีย์ของผู้ใช้ทันทีตามข้อ 8.3

---

## 9. การอัปเกรดภายใน Docker

ชุดนี้ไม่ย้ายข้อมูลจาก Native เข้า Docker แต่จะอัปเกรด schema ใน volume เมื่อเปิดฐานข้อมูลที่รองรับ เมื่อมีการอัปเกรดไบนารี ผู้ดูแลต้องทำตามลำดับนี้

1. อ่าน release notes และ CHANGELOG ของเวอร์ชันใหม่ เพื่อดูว่ามีการเปลี่ยน schema หรือไม่
2. หยุดบริการและทำ backup ตามหัวข้อ 7 ทุกครั้ง แม้จะไม่แน่ใจว่ามีการเปลี่ยน schema
3. เก็บชุดติดตั้งเก่าไว้ (ทั้งโฟลเดอร์หรือ archive) เพื่อใช้ rollback
4. แตกชุดติดตั้งใหม่ วาง `formalys-web` ใหม่ตาม package แล้วรัน
   ```bash
   docker compose -p formalys-home up -d --build --wait
   ```
5. ตรวจสุขภาพตามข้อ 2.4 และลงชื่อเข้าใช้ด้วย key เดิม
6. เก็บ backup ไว้จนกว่าจะยืนยันว่า Home instance ใช้งานได้ปกติ

**การอัปเกรดจาก 0.28 เป็น 0.29** ไม่มีการเปลี่ยน schema (ยังเป็น web schema 10) ข้อมูลเดิมที่ยังไม่มีไฟล์ตั้งค่าจะใช้ค่าเริ่มต้นเดิม ให้หยุดบริการและสำรองข้อมูลก่อน แล้วแทนที่ไฟล์ในชุดติดตั้งด้วยชุด 0.29 ไม่ต้องแก้ volume หากต้องการเปลี่ยน origin ให้ใช้หัวข้อ 5A.4

**การอัปเกรดจาก 0.29 เป็น 0.30** ไม่มีการเปลี่ยน schema (ยังเป็น web schema 10) และไม่ต้องแก้ volume ไฟล์ `config` เดิมที่ไม่มีบรรทัด `instance` และ `env` จะถูกอ่านเป็น `home` และ `DEV` และไม่ถูกเขียนทับตอนเริ่มบริการ ให้คง `.env` เดิมได้ (ถ้ามี `FORMALYS_PROJECT=formalys-home` ก็ใช้ได้ ถ้าไม่มี ค่าเริ่มต้นของ instance `home` ก็เป็น `formalys-home` เหมือนกัน) อย่าเปลี่ยนชื่อ project หรือ `FORMALYS_INSTANCE` ของชุดเดิม เพราะ Compose จะใช้ volume ใหม่ที่ว่างเปล่า ให้หยุดบริการและสำรองข้อมูลก่อน แล้วแทนที่ไฟล์ในชุดติดตั้งด้วยชุด 0.30

**การอัปเกรดจาก 0.18 เป็น 0.19** เมื่อเปิดฐานข้อมูลด้วยไบนารี 0.19 ครั้งแรก ระบบจะอัปเกรด schema 8 เป็น 9 ในธุรกรรมเดียว การผูก Core และข้อมูลของแต่ละแอปยังอยู่ครบ ให้หยุดบริการและเก็บ backup พร้อมชุด Compose 0.18 ก่อนอัปเกรด ใช้ชุด 0.18 ตรวจและกู้คืน backup ก่อนอัปเกรด หลังตรวจแอปในชุด 0.19 แล้วให้สร้างและตรวจ backup ใหม่ การย้อนเวอร์ชัน Core ของแอปใน 0.19 ใช้คำสั่ง preview และ apply ของผู้ดูแลระบบ

**การอัปเกรดจาก 0.17 เป็น 0.18** เมื่อเปิดบริการด้วย image 0.18 ครั้งแรก ฐานข้อมูลจะอัปเกรดจาก schema 7 เป็น 8 ในธุรกรรมเดียว ฟอร์มเดิมยังทำงานแยกกันจนกว่าผู้ดูแลจะผูกกับ core และยังใช้ ID ฟิลด์ ข้อมูล ประวัติ มุมมองที่บันทึกไว้ และสิทธิ์เดิม เก็บ backup ก่อนอัปเกรดและชุด Compose 0.17 สำหรับกู้คืน แล้วสร้าง backup ใหม่สำหรับชุด 0.18 หลังตรวจข้อมูล

**การอัปเกรดจาก 0.16 เป็น 0.17** เมื่อเปิดบริการด้วย image 0.17 ครั้งแรก ฐานข้อมูลใน volume เดิมจะอัปเกรดจาก schema 6 เป็น 7 ในธุรกรรมเดียว เก็บ backup ที่สร้างขณะหยุดบริการและชุด Compose 0.16 ไว้สำหรับ rollback ใช้ชุด 0.16 กับ `verify-backup` และ `recover` ของ backup ก่อนอัปเกรด หลังตรวจข้อมูลแล้วให้สร้าง backup ใหม่สำหรับชุด 0.17

**0.16.0 ใช้ web schema 6 เดิม** (ผู้ออกแบบ `DEV` แก้ไขฟอร์มที่มีรายการแล้วได้แบบเข้ากันได้: เปลี่ยนชื่อฟิลด์ ทำฟิลด์ที่บังคับให้เป็นไม่บังคับ เพิ่มตัวเลือกต่อท้ายฟิลด์ choice และเพิ่มฟิลด์ไม่บังคับต่อท้าย รายการเดิมจะได้ค่าว่างในคอลัมน์ใหม่ ส่วนการเปลี่ยนแปลงที่ไม่เข้ากันยังถูกปฏิเสธด้วย `409`) โดยไม่มีการ migrate ฐานข้อมูล และใช้ launcher `formalys-home` ชุดเดิมโดยไม่ต้องแก้ไขคำสั่งใด ๆ

**0.15.0 ใช้ web schema 6 เดิม** (เพิ่มวงจรชีวิต viewer ในหน้า App Admin สำหรับ app-admin ใน `DEV` ผ่าน `POST /api/members/manage`: สร้าง viewer พร้อมแสดงคีย์ครั้งเดียว หมุนเวียนคีย์ที่ลงชื่อออกจาก session ทันที และลบ viewer โดยใช้ตาราง `principals` / `sessions` / `import_previews` เดิมและไม่มีการ migrate ฐานข้อมูล) และใช้ launcher `formalys-home` กับ entrypoint ชุดเดิมโดยไม่ต้องแก้ไขคำสั่งใด ๆ เมื่ออัปเกรดจาก 0.14.0 ให้ทำตามลำดับข้อ 1–6 ข้างต้นได้ทันที

**0.14.0 ใช้ web schema 6 เดิม** (เพิ่มการนำเข้าข้อมูลรายการจากไฟล์ CSV แบบ preview ก่อนยืนยันในหน้า Records โดยใช้ตาราง `import_previews` เดิมและไม่มีการ migrate ฐานข้อมูล) และใช้ launcher ชุดเดิมโดยไม่ต้องแก้ไขคำสั่งใด ๆ เมื่ออัปเกรดจาก 0.13.0 ให้ทำตามลำดับข้อ 1–6 ข้างต้นได้ทันที ส่วนการอัปเกรดข้ามจาก 0.12.0 มา 0.14.0 จะอัปเกรดฐานข้อมูลจาก schema 5 เป็น schema 6 ตอนเปิดครั้งแรกเช่นเดียวกับ 0.13.0

**0.13.0 ย้าย schema 5 เป็น schema 6** โดยเพิ่มตาราง `saved_views` ที่ว่างเปล่า ฐานข้อมูล schema 0, 3 หรือ 4 จะผ่าน schema 5 ไปเป็น 6 ในการอัปเกรดครั้งเดียว ข้อมูลรายการ แคตตาล็อก form history และ key ไม่เปลี่ยน เมื่ออัปเกรดจาก 0.12 ให้ทำตามลำดับข้อ 1–6 ข้างต้น และหลังจาก 0.13 หรือ 0.14 เปิดไฟล์แล้ว ห้ามเปิดไฟล์นั้นด้วย 0.12 อีก

**ชุด compose ไม่แชร์ข้อมูลกับชุด native** ชุด native เก็บข้อมูลใน `$HOME/.local/share/formalys-home` ส่วนชุดนี้เก็บใน volume ของ Docker การย้ายข้อมูลจาก native มาที่ compose (หรือกลับกัน) เป็นงานแยกต่างหากที่ต้องทำแบบ offline โดยผู้ดูแลเป็นผู้ตัดสินใจ ชุดนี้ไม่ทำให้อัตโนมัติ

---

## 10. การแก้ปัญหาเบื้องต้น

| อาการ | สิ่งที่ควรตรวจ |
|---|---|
| `up --wait` หมดเวลาหรือคอนเทนเนอร์ไม่ healthy | `ps`, แล้ว `logs --tail=200 formalys` ตรวจว่าพอร์ต 18443 ถูกโปรแกรมอื่นใช้อยู่บนโฮสต์หรือไม่ (`ss -ltnp | grep 18443`) |
| `curl` ได้ใบรับรองไม่ถูกต้อง | ใช้ `ca.crt` ที่ดึงจากคอนเทนเนอร์ปัจจุบัน ไม่ใช่ไฟล์จากชุดอื่น และ `--resolve` ตรงกับชื่อ `formalys.test:18443` |
| เบราว์เซอร์แจ้งว่าไม่น่าเชื่อถือ | ตรวจว่า import เฉพาะ `ca.crt` ใน profile ทดสอบ และ hosts มีบรรทัด `127.0.0.1 formalys.test` |
| ข้อมูลหายหรือ key ไม่ตรง | ตรวจว่าใช้ `-p formalys-<instance>` ให้ตรงกับชุด (`formalys-home` สำหรับ `home`) และ `docker volume ls` มี `formalys-<instance>_state` ตัวเดียวต่อ instance ห้ามสร้าง volume ใหม่ทับเอง |
| `up` แจ้งว่า origin หรือโหมดไม่ตรงกับที่บันทึก | ค่าใน `.env` ไม่ตรงกับค่าที่บันทึกไว้ ให้แก้ `.env` ให้ตรงกับค่าเดิม หรือย้าย origin ตามหัวข้อ 5A.4 |
| หลังรีบูตเครื่องบริการไม่ทำงาน | `docker compose -p formalys-home up -d --wait` (ไม่ต้องรัน `init` ซ้ำ) |

---

## 11. ความปลอดภัยและขอบเขต

**ขอบเขตการเข้าถึง**
- บริการใช้ `network_mode: host` และไม่มี `ports:` ที่เปิดให้เครือข่าย ค่าเริ่มต้นฟังที่ `127.0.0.1:18443` ค่าอื่นตั้งได้เฉพาะผ่าน `FORMALYS_LISTEN` ตามหัวข้อ 5A
- ไม่มีการปิดการตรวจ TLS ในทุกเส้นทาง
- การเข้าถึงจากภายนอกทำได้ผ่าน SSH tunnel ตามหัวข้อ 5 หรือ origin สาธารณะตามหัวข้อ 5A เท่านั้น origin สาธารณะยังเป็น DEV sandbox จึงควรใส่ Cloudflare Access หรือ Tailscale ACL ไว้หน้า
- ไฟล์ `.env` และ `TUNNEL_TOKEN` เป็นความลับ ห้าม commit และห้ามวางในแชท

**ความลับและ build context**
- `.dockerignore` และ build context แบบ allowlist ทำให้ไฟล์ key ฐานข้อมูล ใบรับรอง และ backup ไม่ถูกส่งเข้า image
- key ของผู้ออกแบบ (designer key) พิมพ์ออกมาเฉพาะจากคำสั่ง `key` และไม่ถูกบันทึกใน log
- ห้ามนำ `server.key`, designer key, private key ใด ๆ หรือ backup ไปไว้ใน git, ticket, chat หรือไฟล์ที่ซิงก์

**สิทธิ์และการแยกข้อมูล**
- คอนเทนเนอร์รันด้วยผู้ใช้ `nonroot` ตัว volume `state` ถูกเตรียมให้ uid นั้นเป็นเจ้าของผ่าน copy-up ตอนสร้าง volume ครั้งแรก
- สิทธิ์ของ Docker (`docker` group) เทียบเท่า root ผู้ที่เข้าถึงเครื่องได้จึงอ่านข้อมูลใน volume ได้ทั้งหมด
- ข้อมูลไม่ได้เข้ารหัสขณะพัก (at rest) ผู้ดูแลเครื่องจึงเป็นผู้มีสิทธิ์เข้าถึงข้อมูลได้เสมอ
- ระบบนี้ไม่ใช่ระบบป้องกันการดัดแปลงโดยเจ้าของเครื่องเอง

**ข้อจำกัด**
- ใช้ข้อมูลสังเคราะห์เท่านั้น
- รองรับหนึ่ง Home instance ต่อโฮสต์ เพราะ origin และพอร์ตคงที่
- ไม่มีการเชื่อมต่อ EMU ไม่มี deploy ออกภายนอก และไม่มีการแจ้งเตือนหรือ monitoring
- ไม่มีการย้ายข้อมูลจากชุด native โดยอัตโนมัติ และไม่มีการต่ออายุใบรับรองโดยอัตโนมัติ
- หน้า Report ใน Records มีส่วนสรุป (Summary) ตั้งแต่ 0.10.0 ที่แสดงจำนวนค่าของฟิลด์ choice และ checkbox เป็นกราฟแท่ง ใช้กับข้อมูลสังเคราะห์เท่านั้น และไม่บันทึกไว้ในเบราว์เซอร์
- ตั้งแต่ 0.16.0 ผู้ออกแบบ `DEV` บันทึกการแก้ไขฟอร์มที่เข้ากันได้ได้ขณะมีรายการแล้ว: เปลี่ยนชื่อฟิลด์ ทำฟิลด์ที่บังคับเป็นไม่บังคับ เพิ่มตัวเลือกต่อท้ายฟิลด์ choice และเพิ่มฟิลด์ไม่บังคับต่อท้าย การลบ ย้ายลำดับ เปลี่ยนชนิด ทำให้บังคับ หรือแก้ไขตัวเลือกเดิม ยังถูกปฏิเสธด้วย `409`
- ตั้งแต่ 0.15.0 app-admin ใน `DEV` จัดการวงจรชีวิต viewer ในแท็บ App Admin ได้ (สร้าง viewer พร้อมคีย์ครั้งเดียว หมุนเวียนคีย์ที่ลงชื่อออกทันที ลบ viewer) ผ่าน `POST /api/members/manage` โดย `UAT`/`PROD` ยังอ่านตารางสมาชิกอย่างเดียว และยังคงใช้ web schema 6 เดิม
- ตั้งแต่ 0.14.0 ในแผง Transfer ของหน้า Records นำเข้าข้อมูลรายการจากไฟล์ CSV ได้แบบสองขั้นตอน (Preview ก่อน Apply) โดยเพิ่มแถวใหม่ต่อท้ายข้อมูลเดิมเท่านั้น (ไม่ทับข้อมูลเดิม) จำกัดไม่เกิน 100 แถวและ 24,000 ไบต์ ใช้ได้เฉพาะผู้ออกแบบ `DEV` หรือ viewer ใน `DEV` ที่ได้รับสิทธิ์แก้ไขข้อมูล และยังคงใช้ web schema 6 เดิม
- ตั้งแต่ 0.13.0 ในรายการ Records มี **Views** สำหรับเรียกมุมมองที่บันทึกไว้ (ค้นหา เรียง และกรองค่า) ได้ ผู้ออกแบบ `DEV` เท่านั้นที่บันทึกหรือลบมุมมองได้ จำกัด 20 มุมมองต่อแอป และมุมมองไม่รวมอยู่ในไฟล์ export/import
- ตั้งแต่ 0.12.0 ในรายการ Records กรองข้อมูลตามค่าของฟิลด์แบบ choice หรือ Yes/No ได้ โดยคลิกค่าในส่วนสรุปของหน้า Report แล้วรายการ Report และไฟล์ CSV จะแสดงเฉพาะค่านั้น
- ตั้งแต่ 0.11.0 คลิกหัวคอลัมน์ในรายการ Records เพื่อเรียงลำดับข้อมูล และหน้า Report กับไฟล์ CSV จะใช้ลำดับและคำค้นเดียวกับรายการที่แสดงอยู่
- `verify-backup` และ `recover` ใช้ได้เฉพาะกับ backup ที่เชื่อถือได้ซึ่งสร้างขณะหยุด (schema ตรงกับ `formalys-web` ที่ใช้งานอยู่ เช่น schema 9 สำหรับ 0.19, schema 8 สำหรับ 0.18, schema 7 สำหรับ 0.17 และ schema 6 สำหรับ 0.13 ถึง 0.16 และไม่มี sidecar) ต้องตรงกับคีย์ `alice` ปัจจุบัน ไม่เขียนทับผลลัพธ์เดิมใน `/data/home/recovered/<NAME>` ไม่กู้คืนไฟล์ TLS/คีย์ และไม่สลับใช้งานอัตโนมัติ
- การสลับใช้ไฟล์ที่กู้คืนจะย้อนบทบาท สิทธิ์ และคีย์ผู้ใช้กลับไปตามเวลาที่ทำ backup จึงต้องตรวจสอบและเพิกถอนสิทธิ์ที่เปลี่ยนภายหลังด้วยตนเอง

---

## 12. สถานะการตรวจสอบ

ชุดทดสอบของ 0.30.0 ครอบคลุม `scripts/test-home.sh` (UAT และ PROD ทำงานพร้อมกันบนข้อมูลสังเคราะห์ การอ่าน config ของ 0.29 และ state ที่ไม่มี config การคงชื่อ instance เดิมเมื่อ init ซ้ำโดยไม่ตั้ง `FORMALYS_INSTANCE` และการปฏิเสธ state ของ instance อื่น), `scripts/test-compose.sh` (ตรวจ package แบบ static และรันสอง instance คู่กันแบบ staged) และ `scripts/test-recovery.sh` (backup ของ instance ที่ไม่ใช่ `home`) ผลการรันของรอบ 0.30.0 ระบุไว้ใน release notes ยังไม่ได้ทดสอบ Docker Engine จริง Cloudflare Tunnel จริง และการทดสอบผ่านเบราว์เซอร์จริง

ณ การปล่อย 0.30.0 ผ่านการทดสอบ `scripts/test-home.sh` (รวม UAT และ PROD รันพร้อมกัน), `scripts/test-recovery.sh` และ `scripts/test-compose.sh` แบบ static พร้อมการรันสอง instance ผ่าน entrypoint โดยไม่ใช้ Docker และ ณ การปล่อย 0.29.0 ผ่านการทดสอบบนข้อมูลสังเคราะห์ดังนี้ `scripts/test-home.sh` (รวม proxy mode และ move-origin กับ package จริง), `scripts/public-origin-smoke.py`, `scripts/test-recovery.sh` และ `scripts/test-compose.sh` ในส่วนที่ไม่ต้องใช้ Docker (ตรวจ checksum, โครงสร้าง และรายการไฟล์ 9 ไฟล์) เครื่องทดสอบไม่มี Docker Engine จึงยังไม่ได้ทดสอบ `docker compose config`, การรันคอนเทนเนอร์จริง และ Cloudflare Tunnel จริง รวมถึงการทดสอบผ่านเบราว์เซอร์จริง

ณ การปล่อย 0.7.0 การตรวจในสภาพแวดล้อมที่ไม่มี Docker daemon ครอบคลุม `scripts/test-recovery.sh` (ทดสอบ `verify-backup` และ `recover` ของ `formalys-home` ในไดเรกทอรีชั่วคราวส่วนตัว), การทดสอบ entrypoint จาก path ที่ stage ไว้โดยตรง และการตรวจ `docker compose config` ส่วนการทดสอบ `docker compose up`, `run` (`backup`, `verify-backup`, `recover`) และ `scripts/test-compose.sh` บนเครื่องที่มี Docker Engine จริงยังไม่ได้รันในรอบนี้ ก่อนใช้งานจริงให้ทำขั้นตอนเหล่านี้บนเครื่องทดสอบก่อนเสมอ

---

## 13. การสร้างชุดติดตั้งจากซอร์ส

สำหรับผู้พัฒนาที่จะ build package เอง (รายละเอียดคำสั่งอยู่ที่ root `README.md`)

- ต้องมี `formalys-web` เป็นไบนารีสถิต (static) สำหรับ Linux x86_64 ที่ build จากซอร์สด้วย `--locked`
- ใช้สคริปต์ `scripts/package-compose.sh BINARY VERSION OUTPUT_DIR` เพื่อสร้างไฟล์ `formalys-compose-0.30.0-linux-x86_64.tar.gz` และ checksum archive มี 9 ไฟล์ ได้แก่ `compose.yaml`, `Dockerfile`, `.dockerignore`, `.env.example`, `entrypoint.sh`, `README.md`, `LICENSE`, `formalys-home` และ `formalys-web`
- ใช้สคริปต์ `scripts/test-compose.sh ARCHIVE` เพื่อตรวจ package และ `scripts/test-recovery.sh BINARY` เพื่อตรวจคำสั่ง `verify-backup` และ `recover` ก่อนนำไปใช้
- ห้ามนำไบนารีหรือ state ที่ build ไว้ในเครื่องพัฒนาไปใส่ใน git
