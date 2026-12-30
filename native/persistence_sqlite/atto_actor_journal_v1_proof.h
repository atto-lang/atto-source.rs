#ifndef ATTO_ACTOR_JOURNAL_V1_PROOF_H
#define ATTO_ACTOR_JOURNAL_V1_PROOF_H
/* Internal host-only proof. No schema/result fields exist in the v1 ABI. */
#include "atto_actor_journal_v1.h"
#include <openssl/evp.h>
#include <openssl/sha.h>
#include <sqlite3.h>
#include <string.h>

#define ATTO_PROOF_SCHEMA "CREATE TABLE IF NOT EXISTS atto_event_stream_batch_proofs(actor_id TEXT NOT NULL,state_slot TEXT NOT NULL,operation_id TEXT NOT NULL,outbox_count INTEGER NOT NULL CHECK(outbox_count BETWEEN 0 AND 32),digest BLOB NOT NULL CHECK(length(digest)=32),PRIMARY KEY(actor_id,state_slot,operation_id));"
typedef struct { EVP_MD_CTX *ctx; size_t total; } atto_batch_hash;
static int atto_proof_u32(atto_batch_hash *h,size_t n) {
    unsigned char b[4]={(unsigned char)(n>>24),(unsigned char)(n>>16),(unsigned char)(n>>8),(unsigned char)n};
    return EVP_DigestUpdate(h->ctx,b,sizeof(b))==1;
}
static int atto_proof_start(atto_batch_hash *h,size_t events,size_t outbox) {
    h->ctx=NULL;h->total=0;
    if(events<1||events>32||outbox>32)return 0;
    h->ctx=EVP_MD_CTX_new();
    static const char domain[]="atto.native.event.batch.v1";
    return h->ctx&&EVP_DigestInit_ex(h->ctx,EVP_sha256(),NULL)==1&&
        EVP_DigestUpdate(h->ctx,domain,sizeof(domain))==1&&atto_proof_u32(h,events)&&atto_proof_u32(h,outbox);
}
static int atto_proof_add(atto_batch_hash *h,const void *p,size_t n) {
    if(!p||n<1||n>4096||n>65536-h->total)return 0;
    h->total+=n;
    return atto_proof_u32(h,n)&&EVP_DigestUpdate(h->ctx,p,n)==1;
}
static int atto_proof_finish(atto_batch_hash *h,int ok,unsigned char digest[32]) {
    unsigned int n=0;
    ok=ok&&EVP_DigestFinal_ex(h->ctx,digest,&n)==1&&n==32;
    EVP_MD_CTX_free(h->ctx);return ok;
}
static int atto_attempt_proof(const atto_event_command *c,unsigned char digest[32]) {
    atto_batch_hash h;
    int ok=atto_proof_start(&h,c->event_count,c->outbox_count);
    if(ok&&(!c->events||(c->outbox_count&&!c->outbox)))ok=0;
    for(size_t i=0;ok&&i<c->event_count;i++)ok=atto_proof_add(&h,c->events[i].bytes,c->events[i].length);
    for(size_t i=0;ok&&i<c->outbox_count;i++)ok=atto_proof_add(&h,c->outbox[i].bytes,c->outbox[i].length);
    return atto_proof_finish(&h,ok,digest);
}
static int atto_proof_scope(sqlite3_stmt *s,const char *actor,const char *slot) {
    return sqlite3_bind_text(s,1,actor,-1,SQLITE_TRANSIENT)==SQLITE_OK&&sqlite3_bind_text(s,2,slot,-1,SQLITE_TRANSIENT)==SQLITE_OK;
}
static int atto_write_batch_proof(sqlite3 *db,const atto_event_command *c) {
    unsigned char digest[32];sqlite3_stmt *s=NULL;
    if(!atto_attempt_proof(c,digest))return ATTO_EVENT_INVALID;
    if(sqlite3_prepare_v2(db,"INSERT INTO atto_event_stream_batch_proofs VALUES(?1,?2,?3,?4,?5)",-1,&s,NULL)!=SQLITE_OK)return ATTO_EVENT_IO;
    int ok=atto_proof_scope(s,c->actor_id,c->state_slot)&&sqlite3_bind_text(s,3,c->operation_id,-1,SQLITE_TRANSIENT)==SQLITE_OK&&
        sqlite3_bind_int64(s,4,(sqlite3_int64)c->outbox_count)==SQLITE_OK&&sqlite3_bind_blob(s,5,digest,32,SQLITE_TRANSIENT)==SQLITE_OK&&sqlite3_step(s)==SQLITE_DONE;
    sqlite3_finalize(s);return ok?ATTO_EVENT_OK:ATTO_EVENT_IO;
}
/* Consume bounded ordered rows under the caller's transaction. */
static int atto_proof_rows(sqlite3_stmt *s,atto_batch_hash *h,uint64_t first,size_t count) {
    size_t seen=0;int rc;
    while((rc=sqlite3_step(s))==SQLITE_ROW){
        if(seen>=count||sqlite3_column_type(s,0)!=SQLITE_INTEGER||sqlite3_column_int64(s,0)!=(sqlite3_int64)(first+seen))return ATTO_EVENT_CORRUPT;
        sqlite3_int64 n=sqlite3_column_int64(s,1);
        if(n<1||n>4096||sqlite3_column_type(s,1)!=SQLITE_INTEGER)return ATTO_EVENT_CORRUPT;
        const void *payload=sqlite3_column_blob(s,2),*digest=sqlite3_column_blob(s,3);
        unsigned char actual[32];
        if(!payload||sqlite3_column_bytes(s,2)!=n||!digest||sqlite3_column_bytes(s,3)!=32||!SHA256(payload,(size_t)n,actual)||memcmp(actual,digest,32)||!atto_proof_add(h,payload,(size_t)n))return ATTO_EVENT_CORRUPT;
        seen++;
    }
    if(rc!=SQLITE_DONE)return ATTO_EVENT_IO;
    return seen==count?ATTO_EVENT_OK:ATTO_EVENT_CORRUPT;
}
static int atto_verify_batch_proof(sqlite3 *db,const char *actor,const char *slot,const char *op,uint64_t from,uint64_t to,const atto_event_command *attempt) {
    if(to<=from||to-from>32)return ATTO_EVENT_CORRUPT;
    sqlite3_stmt *s=NULL;unsigned char saved[32],actual[32];
    if(sqlite3_prepare_v2(db,"SELECT outbox_count,digest FROM atto_event_stream_batch_proofs WHERE actor_id=?1 AND state_slot=?2 AND operation_id=?3",-1,&s,NULL)!=SQLITE_OK)return ATTO_EVENT_IO;
    int ok=atto_proof_scope(s,actor,slot)&&sqlite3_bind_text(s,3,op,-1,SQLITE_TRANSIENT)==SQLITE_OK;
    int rc=ok?sqlite3_step(s):SQLITE_ERROR;
    if(rc!=SQLITE_ROW){sqlite3_finalize(s);return rc==SQLITE_DONE?ATTO_EVENT_CORRUPT:ATTO_EVENT_IO;}
    sqlite3_int64 out=sqlite3_column_int64(s,0);
    const void *d=sqlite3_column_blob(s,1);
    if(sqlite3_column_type(s,0)!=SQLITE_INTEGER||out<0||out>32||!d||sqlite3_column_bytes(s,1)!=32){sqlite3_finalize(s);return ATTO_EVENT_CORRUPT;}
    memcpy(saved,d,32);sqlite3_finalize(s);
    atto_batch_hash h;
    int status=ATTO_EVENT_IO;
    if(!atto_proof_start(&h,(size_t)(to-from),(size_t)out))goto finish;
    if(sqlite3_prepare_v2(db,"SELECT version,length(payload),payload,payload_sha256 FROM atto_event_stream_events WHERE actor_id=?1 AND state_slot=?2 AND version>?3 AND version<=?4 ORDER BY version",-1,&s,NULL)!=SQLITE_OK)goto finish;
    ok=atto_proof_scope(s,actor,slot)&&sqlite3_bind_int64(s,3,(sqlite3_int64)from)==SQLITE_OK&&sqlite3_bind_int64(s,4,(sqlite3_int64)to)==SQLITE_OK;
    status=ok?atto_proof_rows(s,&h,from+1,(size_t)(to-from)):ATTO_EVENT_IO;
    sqlite3_finalize(s);
    if(status!=ATTO_EVENT_OK)goto finish;
    status=ATTO_EVENT_IO;
    if(sqlite3_prepare_v2(db,"SELECT item_index,length(payload),payload,payload_sha256 FROM atto_event_stream_outbox WHERE actor_id=?1 AND state_slot=?2 AND operation_id=?3 ORDER BY item_index",-1,&s,NULL)!=SQLITE_OK)goto finish;
    ok=atto_proof_scope(s,actor,slot)&&sqlite3_bind_text(s,3,op,-1,SQLITE_TRANSIENT)==SQLITE_OK;
    status=ok?atto_proof_rows(s,&h,0,(size_t)out):ATTO_EVENT_IO;
    sqlite3_finalize(s);
finish:
    ok=atto_proof_finish(&h,status==ATTO_EVENT_OK,actual);
    if(status!=ATTO_EVENT_OK)return status;
    if(!ok||memcmp(saved,actual,32))return ATTO_EVENT_CORRUPT;
    if(attempt&&(!atto_attempt_proof(attempt,actual)||memcmp(saved,actual,32)))return ATTO_EVENT_OPERATION_CONFLICT;
    return ATTO_EVENT_OK;
}
#endif
